import { useEffect, useRef, useState } from "react"
import { Menu } from "@base-ui/react/menu"
import {
  ArrowUpCircleIcon,
  ChevronDownIcon,
  FilePlus2Icon,
  FileUpIcon,
  FolderOpenIcon,
  KeyboardIcon,
  SearchIcon,
  SettingsIcon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { fill } from "@/i18n/index.ts"
import { isMac, keyCap } from "@/state/keys.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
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
  const { stagedVersion, restartToUpdate } = useAppUpdater()
  return (
    <header className="flex h-9 shrink-0 items-center gap-3 border-b bg-panel px-2">
      <div className="flex shrink-0 items-center gap-1.5">
        <span data-ui="label" className="shrink-0 font-medium whitespace-nowrap">
          QuakeNeko
        </span>
        <span
          data-ui="label"
          data-mode-badge={mode}
          className={cn(
            "inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 text-[10px] font-medium whitespace-nowrap",
            mode === "live"
              ? "border-live/40 bg-live/10 text-live"
              : "border-accent/40 bg-accent/10 text-accent"
          )}
        >
          {t(mode === "live" ? "mode.live" : "mode.file")}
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
        </>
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

/** LED, source name and link state; the menu connects and shows the detail. */
function SourceControl() {
  const { t } = useLocale()
  const phase = useSessionSelector((state) => state.phase)
  const source = useSessionSelector((state) => state.source)
  const detail = useSessionSelector((state) => state.detail)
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
          <Menu.Popup className={cn(MENU_POPUP, "max-w-96")}>
            <div className="px-2 py-1 text-[11px] break-words text-muted-foreground">
              {detail || source || "—"}
            </div>
            <Menu.Separator className="my-1 h-px bg-border" />
            <Menu.Item
              data-menu={up ? "disconnect" : "connect"}
              className={MENU_ITEM}
              onClick={() => {
                void (up ? engine.disconnect() : engine.connect()).catch(
                  () => undefined
                )
              }}
            >
              {up ? t("action.disconnect") : t("action.connect")}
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
      actions.goLive()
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
