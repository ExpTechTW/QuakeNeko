import { useEffect, useRef, useState } from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ArrowUpCircleIcon,
  ChevronDownIcon,
  DownloadIcon,
  FilePlus2Icon,
  FileUpIcon,
  FolderOpenIcon,
  HistoryIcon,
  KeyboardIcon,
  SearchIcon,
  SettingsIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import {
  historySourcesOf,
  protocolLabel,
  readSources,
} from "@/engine/sources.ts"
import { localStamp } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useEventActions,
  useKeyRegistry,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import { isNowInput, parseTimeInput } from "@/state/timeparse.ts"
import { useAppUpdater, versionLabel } from "@/state/updater.ts"
import { cn } from "cn"
import { MENU_ITEM, MENU_POPUP, MENU_POSITIONER } from "./menu.ts"
import { MonitorControl } from "./MonitorControl.tsx"

/** Wordmark, mode controls, time field, shortcuts and Settings. */
export function TopBar() {
  const { t } = useLocale()
  const actions = useActions()
  const mode = useAppMode()
  const engine = useEngine()
  const mseed = useSessionSelector((state) => state.mseed)
  const version = useSessionSelector((state) => state.version)
  const { stagedVersion, restartToUpdate } = useAppUpdater()
  const ver = version ? versionLabel(version) : ""
  return (
    <header className="flex h-9 shrink-0 items-center gap-3 border-b bg-panel px-2">
      <div className="flex shrink-0 items-center gap-1.5">
        <NekoLogo className="size-4.5 shrink-0 text-foreground" />
        <span
          data-ui="label"
          data-app-title
          className="shrink-0 font-medium whitespace-nowrap"
        >
          QuakeNeko
          {ver ? (
            <span className="font-mono font-normal text-muted-foreground">
              {" "}
              • {ver}
            </span>
          ) : null}
        </span>
        <span
          data-ui="label"
          data-mode-badge={mode}
          className={cn(
            "inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 text-[10px] font-medium whitespace-nowrap",
            mode === "live"
              ? "border-live/40 bg-live/10 text-live"
              : mode === "history"
                ? "border-phase-p/40 bg-phase-p/10 text-phase-p"
                : "border-accent/40 bg-accent/10 text-accent"
          )}
        >
          {t(
            mode === "live"
              ? "mode.live"
              : mode === "history"
                ? "mode.history"
                : "mode.file"
          )}
        </span>
      </div>
      {mode === "live" ? (
        <>
          <SourceControl />
          <MonitorControl />
          <Button
            data-ui="control"
            data-open-file-window
            size="xs"
            variant="outline"
            className="shrink-0 gap-1"
            title={t("mode.open_file_tip")}
            onClick={() => {
              void engine.openFileWindow().catch(() => undefined)
            }}
          >
            <FolderOpenIcon className="size-3" />
            {t("mode.open_file")}
          </Button>
          <Button
            data-ui="control"
            data-open-history-window
            size="xs"
            variant="outline"
            className="shrink-0 gap-1"
            title={t("mode.open_history_tip")}
            onClick={() => {
              void engine.openHistoryWindow().catch(() => undefined)
            }}
          >
            <HistoryIcon className="size-3" />
            {t("mode.open_history")}
          </Button>
        </>
      ) : mode === "history" ? (
        <HistoryQueryBar />
      ) : (
        <>
          <Button
            data-ui="control"
            data-import-mseed
            size="xs"
            variant={mseed ? "outline" : "default"}
            className="shrink-0 gap-1"
            title={t("file.import_tip")}
            onClick={() => {
              void engine.pickMseedFiles(false).catch(() => undefined)
            }}
          >
            <FileUpIcon className="size-3" />
            {t("file.import")}
          </Button>
          {mseed ? (
            <>
              <Button
                data-ui="control"
                data-append-mseed
                size="xs"
                variant="ghost"
                className="shrink-0 gap-1"
                title={t("file.append_tip")}
                onClick={() => {
                  void engine.pickMseedFiles(true).catch(() => undefined)
                }}
              >
                <FilePlus2Icon className="size-3" />
                {t("file.append")}
              </Button>
              <span
                data-ui="label"
                data-mseed-summary
                className="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
                title={mseed.files.join(", ")}
              >
                {fill(t("file.loaded_summary"), {
                  files: String(mseed.files.length),
                  channels: String(mseed.channels.length),
                })}
              </span>
            </>
          ) : null}
        </>
      )}
      <div className="min-w-0 flex-1" />
      {stagedVersion ? (
        <Button
          data-ui="control"
          data-restart-update
          size="xs"
          variant="default"
          className="shrink-0 gap-1"
          title={fill(t("update.ready_tip"), {
            version: versionLabel(stagedVersion),
          })}
          onClick={restartToUpdate}
        >
          <ArrowUpCircleIcon className="size-3" />
          {fill(t("update.restart_button"), {
            version: versionLabel(stagedVersion),
          })}
        </Button>
      ) : null}
      <TimeField />
      <div className="flex shrink-0 items-center gap-0.5">
        <Button
          data-ui="control"
          data-open="shortcuts"
          size="icon"
          variant="ghost"
          aria-label={t("top.shortcuts")}
          title={`${t("top.shortcuts")} (?)`}
          onClick={() => actions.openModal({ kind: "shortcuts" })}
        >
          <KeyboardIcon className="size-3.5" />
        </Button>
        <Button
          data-ui="control"
          data-open="settings"
          size="icon"
          variant="ghost"
          aria-label={t("action.settings")}
          title={`${t("action.settings")} (${keyCap("Mod", isMac())},)`}
          onClick={() => actions.openModal({ kind: "settings" })}
        >
          <SettingsIcon className="size-3.5" />
        </Button>
      </div>
    </header>
  )
}

/** LED, source name(s) and link state; the menu lists every active source and opens source settings. */
function SourceControl() {
  const { t } = useLocale()
  const actions = useActions()
  const phase = useSessionSelector((state) => state.phase)
  const source = useSessionSelector((state) => state.source)
  const detail = useSessionSelector((state) => state.detail)
  const sources = useSessionSelector((state) => state.sources)
  const engine = useEngine()
  const up =
    phase === "connected" || phase === "connecting" || phase === "reconnecting"
  const failed = phase === "error"
  const state =
    phase === "error"
      ? fill(t("source.error"), { detail: detail || "—" })
      : t(`source.${phase}`) === `source.${phase}`
        ? phase
        : t(`source.${phase}`)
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
                  ? "bg-accent"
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
          <Menu.Popup className={cn(MENU_POPUP, "min-w-64 max-w-96")}>
            {sources.length > 0 ? (
              <div className="flex flex-col gap-1 px-2 py-1">
                {sources.map((item) => (
                  <div
                    key={item.id}
                    className="flex items-center gap-1.5 text-[11px]"
                  >
                    <span
                      className={cn(
                        "size-1.5 shrink-0 rounded-full",
                        item.phase === "connected"
                          ? "bg-live"
                          : item.phase === "error"
                            ? "bg-danger"
                            : item.phase === "disconnected"
                              ? "bg-dim"
                              : "bg-accent"
                      )}
                    />
                    <span className="truncate font-medium">{item.name}</span>
                    <span className="rounded-[2px] border px-1 font-mono text-[9px] text-muted-foreground">
                      {protocolLabel(item.protocol)}
                    </span>
                    <span className="ml-auto shrink-0 font-mono text-[10px] text-muted-foreground">
                      {item.channels > 0
                        ? fill(t("sources.channel_count"), {
                            n: String(item.channels),
                          })
                        : item.detail || item.phase}
                    </span>
                  </div>
                ))}
              </div>
            ) : (
              <div className="px-2 py-1 text-[11px] break-words text-muted-foreground">
                {detail || source || "—"}
              </div>
            )}
            <Menu.Separator className="my-1 h-px bg-border" />
            <Menu.Item
              data-menu={up ? "disconnect" : "connect"}
              className={MENU_ITEM}
              onClick={() => {
                if (up) {
                  void engine.disconnect().catch(() => undefined)
                } else {
                  const configured = readSources()
                  const hasEnabled = configured.some((s) => s.enabled)
                  void (hasEnabled
                    ? engine.connectSources(configured)
                    : engine.connect()
                  ).catch(() => undefined)
                }
              }}
            >
              {up ? t("action.disconnect") : t("action.connect")}
            </Menu.Item>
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

/** `⌘G`: type a time, Enter moves the wave pane there (display zone). */
function TimeField() {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const keys = useKeyRegistry()
  const { offsetSeconds } = useTimeZone()
  const [text, setText] = useState("")
  const [invalid, setInvalid] = useState(false)
  const inputRef = useRef<HTMLInputElement>(null)
  const mac = isMac()

  useEffect(() => {
    keys.setTimeField(() => {
      inputRef.current?.focus()
      inputRef.current?.select()
    })
    return () => keys.setTimeField(null)
  }, [keys])

  function submit() {
    if (text.trim() === "") {
      return
    }
    if (isNowInput(text)) {
      events.returnToLive()
      setInvalid(false)
      inputRef.current?.blur()
      return
    }
    const clock = now()
    const centre = parseTimeInput(text, clock, offsetSeconds)
    if (centre === null) {
      setInvalid(true)
      return
    }
    setInvalid(false)
    actions.goTo(centre, clock)
    inputRef.current?.blur()
  }

  return (
    <div className="relative shrink-0">
      <SearchIcon className="pointer-events-none absolute top-1/2 left-1.5 size-3 -translate-y-1/2 text-muted-foreground" />
      <input
        ref={inputRef}
        data-ui="control"
        data-time-field
        aria-label={t("top.goto")}
        aria-invalid={invalid}
        placeholder={`${t("top.goto")} (${keyCap("Mod", mac)}${mac ? "" : "+"}G)`}
        value={text}
        className={cn(
          "h-[22px] w-56 rounded-[3px] border bg-transparent pr-2 pl-6 font-mono text-[12px] outline-none placeholder:font-sans placeholder:text-muted-foreground focus-visible:border-accent",
          invalid ? "border-danger focus-visible:border-danger" : "border-input"
        )}
        onChange={(change) => {
          setText(change.target.value)
          setInvalid(false)
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault()
            submit()
          }
        }}
        onBlur={() => setInvalid(false)}
      />
      {invalid ? (
        <p
          data-ui="label"
          data-time-error
          role="alert"
          className="absolute top-full right-0 z-50 mt-1 w-72 rounded-[3px] border bg-raised px-2 py-1 text-[11px] text-danger shadow-[0_4px_12px_rgb(0_0_0/0.3)]"
        >
          {t("top.goto_invalid")}
        </p>
      ) : null}
    </div>
  )
}

const HISTORY_SPANS = [
  { secs: 300, key: "history.span_5m" },
  { secs: 600, key: "history.span_10m" },
  { secs: 1800, key: "history.span_30m" },
  { secs: 3600, key: "history.span_1h" },
  { secs: 7200, key: "history.span_2h" },
] as const

function formatLocalInput(epoch: number, offsetSeconds: number): string {
  const stamp = localStamp(epoch, offsetSeconds)
  return stamp === "\u2014" ? "" : stamp
}

/** History-mode query bar: source + start time + duration -> fetch 3-C waveforms from FDSN / WaveServer. */
function HistoryQueryBar() {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const engine = useEngine()
  const now = useEngineNow()
  const history = useSessionSelector((state) => state.history)
  const historySources = historySourcesOf(readSources())
  const [sourceId, setSourceId] = useState<string>(
    () => historySources[0]?.id ?? ""
  )
  const selectedSource =
    historySources.find((s) => s.id === sourceId) ?? historySources[0]
  const [spanS, setSpanS] = useState<number>(600)
  const [startText, setStartText] = useState<string>(() =>
    formatLocalInput(Math.floor(now()) - 690, offsetSeconds)
  )
  const [invalid, setInvalid] = useState(false)
  const loading = history?.state === "loading"

  useEffect(() => {
    if (history?.t0 !== null && history?.t0 !== undefined) {
      setStartText(formatLocalInput(history.t0, offsetSeconds))
      if (history.t1 !== null && history.t1 > history.t0) {
        const diff = Math.round(history.t1 - history.t0)
        if (HISTORY_SPANS.some((s) => s.secs === diff)) {
          setSpanS(diff)
        }
      }
    }
  }, [history?.t0, history?.t1, offsetSeconds])

  function submit() {
    const clock = Math.floor(now())
    const parsed = parseTimeInput(startText, clock, offsetSeconds)
    if (parsed === null || !Number.isFinite(parsed)) {
      setInvalid(true)
      return
    }
    setInvalid(false)
    const t0 = parsed
    const t1 = Math.min(clock, t0 + spanS)
    if (t1 <= t0) {
      setInvalid(true)
      return
    }
    void engine
      .fetchHistory(t0, t1, {
        fdsnUrl: selectedSource?.endpoint,
        protocol: selectedSource?.protocol,
        filter: selectedSource?.filter || undefined,
      })
      .catch(() => undefined)
  }

  return (
    <div className="flex min-w-0 items-center gap-1.5">
      {historySources.length > 1 ? (
        <select
          data-ui="control"
          data-history-source
          aria-label={t("settings.cat_sources")}
          value={selectedSource?.id ?? ""}
          onChange={(ev) => setSourceId(ev.target.value)}
          className="h-[26px] max-w-44 rounded-[3px] border border-input bg-panel px-2 text-[12px] text-foreground outline-none focus-visible:border-accent"
        >
          {historySources.map((src) => (
            <option key={src.id} value={src.id}>
              {src.name}
            </option>
          ))}
        </select>
      ) : null}
      <Input
        data-ui="control"
        data-history-start
        aria-label={t("history.start_time")}
        aria-invalid={invalid}
        value={startText}
        placeholder="YYYY-MM-DD HH:MM:SS"
        className={cn(
          "h-[26px] w-44 font-mono text-[12px]",
          invalid && "border-danger"
        )}
        onChange={(ev) => {
          setStartText(ev.target.value)
          setInvalid(false)
        }}
        onKeyDown={(ev) => {
          if (ev.key === "Enter") {
            ev.preventDefault()
            submit()
          }
        }}
      />
      <select
        data-ui="control"
        data-history-span
        aria-label={t("history.duration")}
        value={spanS}
        onChange={(ev) => setSpanS(Number(ev.target.value))}
        className="h-[26px] rounded-[3px] border border-input bg-panel px-2 text-[12px] text-foreground outline-none focus-visible:border-accent"
      >
        {HISTORY_SPANS.map((opt) => (
          <option key={opt.secs} value={opt.secs}>
            {t(opt.key)}
          </option>
        ))}
      </select>
      <Button
        data-ui="control"
        data-history-fetch
        size="sm"
        variant={history?.state === "ready" ? "outline" : "default"}
        disabled={loading}
        className="h-[26px] shrink-0 gap-1.5 px-2.5 text-[12px] font-medium"
        onClick={submit}
      >
        {loading ? (
          <Spinner className="size-3.5" />
        ) : (
          <DownloadIcon className="size-3.5" />
        )}
        {loading ? t("history.loading_short") : t("history.fetch")}
      </Button>
      {history?.state === "ready" ? (
        <span
          data-ui="label"
          data-history-summary
          className="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
        >
          {fill(t("history.loaded_summary"), {
            channels: String(history.channels.length),
          })}
        </span>
      ) : history?.state === "error" && history.error ? (
        <span
          data-ui="label"
          data-history-error
          className="min-w-0 truncate text-[11px] text-danger"
          title={history.error}
        >
          {history.error}
        </span>
      ) : null}
    </div>
  )
}
