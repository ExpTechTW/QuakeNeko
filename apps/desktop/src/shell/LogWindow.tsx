import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react"
import { invoke } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"
import {
  ArrowDownToLineIcon,
  CheckIcon,
  CopyIcon,
  FolderOpenIcon,
  ScrollTextIcon,
  SearchIcon,
  Trash2Icon,
  XIcon,
} from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { Tabs, TabsList, TabsPanel, TabsTab } from "@/components/ui/tabs.tsx"
import { translate, type Locale } from "@/i18n/index.ts"
import { MemoryPage } from "@/shell/MemoryPage.tsx"
import { useGeneral } from "@/state/config.ts"
import { cn } from "cn"

type LogLevel = "error" | "warn" | "info" | "debug" | "trace"
type FilterLevel = "all" | "error" | "warn" | "info" | "debug"

export interface LogEntry {
  seq: number
  time: string
  level: string
  target: string
  message: string
}

const MAX_CLIENT_ENTRIES = 2500
/** Streamed entries wait for the next frame, or until this many are queued. */
const FLUSH_AT = 500

/**
 * Appends streamed entries as appending them one at a time would: an entry
 * whose seq repeats the last one's is skipped, and only the newest `max`
 * stay. Returns `prev` itself when nothing is added.
 */
export function appendLogEntries(
  prev: LogEntry[],
  batch: LogEntry[],
  max: number
): LogEntry[] {
  let last = prev.length > 0 ? prev[prev.length - 1]?.seq : undefined
  const added: LogEntry[] = []
  for (const item of batch) {
    if (item.seq === last) {
      continue
    }
    added.push(item)
    last = item.seq
  }
  if (added.length === 0) {
    return prev
  }
  const next = prev.concat(added)
  return next.length > max ? next.slice(next.length - max) : next
}

const LEVEL_STYLES: Record<
  LogLevel,
  {
    short: string
    badge: string
    row: string
    message: string
    pillActive: string
    dot: string
  }
> = {
  error: {
    short: "ERR",
    badge: "border-danger/40 bg-danger/10 text-danger font-semibold",
    row: "border-l-2 border-l-danger bg-danger/[0.06] hover:bg-danger/[0.11]",
    message: "text-danger",
    pillActive: "border-danger/50 bg-danger/10 text-danger",
    dot: "bg-danger",
  },
  warn: {
    short: "WRN",
    badge: "border-warn/40 bg-warn/10 text-warn font-semibold",
    row: "border-l-2 border-l-warn bg-warn/[0.05] hover:bg-warn/[0.10]",
    message: "text-warn",
    pillActive: "border-warn/50 bg-warn/10 text-warn",
    dot: "bg-warn",
  },
  // Info and below are neutral: only errors and warnings carry a status
  // colour (docs/DESIGN.md, "Status and channel health"); the level's code says
  // the rest.
  info: {
    short: "INF",
    badge: "border-foreground/30 bg-foreground/5 text-foreground font-medium",
    row: "border-l-2 border-l-transparent hover:bg-raised/70",
    message: "text-foreground/95",
    pillActive: "border-foreground/40 bg-foreground/10 text-foreground",
    dot: "bg-foreground",
  },
  debug: {
    short: "DBG",
    badge:
      "border-muted-foreground/35 bg-muted-foreground/10 text-muted-foreground",
    row: "border-l-2 border-l-transparent hover:bg-raised/60",
    message: "text-muted-foreground",
    pillActive:
      "border-muted-foreground/50 bg-muted-foreground/15 text-foreground",
    dot: "bg-muted-foreground",
  },
  trace: {
    short: "TRC",
    badge: "border-border bg-raised text-muted-foreground",
    row: "border-l-2 border-l-transparent hover:bg-raised/50",
    message: "text-muted-foreground",
    pillActive: "border-border bg-raised text-foreground",
    dot: "bg-dim",
  },
}

function normalizeLevel(level: string): LogLevel {
  switch (level.toLowerCase()) {
    case "error":
      return "error"
    case "warn":
    case "warning":
      return "warn"
    case "debug":
      return "debug"
    case "trace":
      return "trace"
    default:
      return "info"
  }
}

function shortTarget(target: string): string {
  const parts = target.split("::")
  if (parts.length <= 2) {
    return target
  }
  return `${parts[0]}::${parts[parts.length - 1]}`
}

function formatLine(entry: LogEntry): string {
  return `${entry.time} [${entry.level.toUpperCase()}] [${entry.target}] ${entry.message}`
}

/** The log window (`index.html?mode=log`): the log, and the app's memory. */
export function LogWindow() {
  // The engine's language, from the boot cache until its view arrives
  // (src/main.tsx attaches this window's settings mirror).
  const { locale } = useGeneral()
  const t = (key: string) => translate(locale, key)

  useEffect(() => {
    document.documentElement.lang = locale
    document.title = `QuakeNeko — ${t("log.header")}`
    void import("@tauri-apps/api/window")
      .then(({ getCurrentWindow }) =>
        getCurrentWindow().setTitle(`QuakeNeko — ${t("log.header")}`)
      )
      .catch(() => undefined)
  }, [locale])

  return (
    <Tabs
      data-log-window
      defaultValue="log"
      className="flex h-svh flex-col overflow-hidden bg-background text-ui text-foreground"
    >
      <div className="flex h-[var(--toolbar-h)] shrink-0 items-center gap-3 border-b bg-panel px-3">
        <NekoLogo className="size-4 shrink-0 text-foreground" />
        <TabsList className="flex items-center gap-1">
          <TabsTab look="bar" value="log">
            {t("log.tab.log")}
          </TabsTab>
          <TabsTab look="bar" value="memory">
            {t("log.tab.memory")}
          </TabsTab>
        </TabsList>
      </div>
      {/* Kept while hidden: it goes on taking entries in. */}
      <TabsPanel
        value="log"
        keepMounted
        className="flex min-h-0 flex-1 flex-col data-hidden:hidden"
      >
        <LogPage locale={locale} />
      </TabsPanel>
      <TabsPanel value="memory" className="flex min-h-0 flex-1 flex-col">
        <MemoryPage locale={locale} />
      </TabsPanel>
    </Tabs>
  )
}

/**
 * The live, level-coloured log. Receives the initial snapshot via
 * `log_entries` and live entries via `"log-entry"`.
 */
function LogPage({ locale }: { locale: Locale }) {
  const t = (key: string) => translate(locale, key)
  const [entries, setEntries] = useState<LogEntry[]>([])
  const [filter, setFilter] = useState<FilterLevel>("all")
  const [query, setQuery] = useState("")
  const [autoScroll, setAutoScroll] = useState(true)
  const [copiedAll, setCopiedAll] = useState(false)
  const [copiedSeq, setCopiedSeq] = useState<number | null>(null)
  const [logPath, setLogPath] = useState<string | null>(null)
  const scrollerRef = useRef<HTMLDivElement>(null)
  const copyTimer = useRef(0)
  /** Streamed entries not drawn yet (see the `log-entry` listener). */
  const queued = useRef<LogEntry[]>([])

  useEffect(() => () => window.clearTimeout(copyTimer.current), [])

  useEffect(() => {
    let active = true
    void invoke<LogEntry[]>("log_entries")
      .then((initial) => {
        if (active && Array.isArray(initial)) {
          // The snapshot replaces whatever was streamed before it.
          queued.current = []
          setEntries(initial)
        }
      })
      .catch(() => undefined)
    void invoke<string | null>("log_dir")
      .then((dir) => {
        if (active && dir) {
          setLogPath(dir)
        }
      })
      .catch(() => undefined)

    // Tauri delivers each entry in its own task; queue them and draw once
    // per frame. A window that does not paint (hidden) still takes them in
    // every FLUSH_AT entries, so the queue stays bounded.
    let frame = 0
    const flush = () => {
      cancelAnimationFrame(frame)
      frame = 0
      const batch = queued.current
      queued.current = []
      if (active && batch.length > 0) {
        setEntries((prev) => appendLogEntries(prev, batch, MAX_CLIENT_ENTRIES))
      }
    }

    let unlisten: (() => void) | null = null
    void listen<LogEntry>("log-entry", (event) => {
      if (!active || !event.payload) {
        return
      }
      queued.current.push(event.payload)
      if (queued.current.length >= FLUSH_AT) {
        flush()
      } else if (frame === 0) {
        frame = requestAnimationFrame(flush)
      }
    })
      .then((fn) => {
        if (active) {
          unlisten = fn
        } else {
          fn()
        }
      })
      .catch(() => undefined)

    return () => {
      active = false
      cancelAnimationFrame(frame)
      queued.current = []
      unlisten?.()
    }
  }, [])

  const counts = useMemo(() => {
    let error = 0
    let warn = 0
    let info = 0
    let debug = 0
    for (const item of entries) {
      const lvl = normalizeLevel(item.level)
      if (lvl === "error") {
        error += 1
      } else if (lvl === "warn") {
        warn += 1
      } else if (lvl === "info") {
        info += 1
      } else {
        debug += 1
      }
    }
    return { all: entries.length, error, warn, info, debug }
  }, [entries])

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase()
    return entries.filter((item) => {
      const lvl = normalizeLevel(item.level)
      if (filter === "error" && lvl !== "error") {
        return false
      }
      if (filter === "warn" && lvl !== "warn") {
        return false
      }
      if (filter === "info" && lvl !== "info") {
        return false
      }
      if (filter === "debug" && lvl !== "debug" && lvl !== "trace") {
        return false
      }
      if (q.length > 0) {
        return (
          item.message.toLowerCase().includes(q) ||
          item.target.toLowerCase().includes(q) ||
          item.time.toLowerCase().includes(q)
        )
      }
      return true
    })
  }, [entries, filter, query])

  // Follow every change of the shown rows, not just of their count: a full
  // log drops its oldest rows as new ones come, and the count stays put.
  useEffect(() => {
    if (!autoScroll) {
      return
    }
    const el = scrollerRef.current
    if (el) {
      el.scrollTop = el.scrollHeight
    }
  }, [autoScroll, filtered])

  const copyFiltered = () => {
    if (!navigator.clipboard || filtered.length === 0) {
      return
    }
    const text = filtered.map(formatLine).join("\n")
    void navigator.clipboard
      .writeText(text)
      .then(() => {
        setCopiedAll(true)
        window.clearTimeout(copyTimer.current)
        copyTimer.current = window.setTimeout(() => setCopiedAll(false), 1500)
      })
      .catch(() => undefined)
  }

  const copyOne = useCallback((entry: LogEntry) => {
    if (!navigator.clipboard) {
      return
    }
    void navigator.clipboard
      .writeText(formatLine(entry))
      .then(() => {
        setCopiedSeq(entry.seq)
        window.clearTimeout(copyTimer.current)
        copyTimer.current = window.setTimeout(() => setCopiedSeq(null), 1200)
      })
      .catch(() => undefined)
  }, [])

  const copyLabel = t("log.copy")
  const copiedLabel = t("log.copied")

  const handleClear = () => {
    queued.current = []
    setEntries([])
    void invoke("log_clear").catch(() => undefined)
  }

  const filterPills: {
    id: FilterLevel
    label: string
    count: number
    dot?: string
    activeClass: string
  }[] = [
    {
      id: "all",
      label: t("log.all"),
      count: counts.all,
      activeClass: "border-accent/50 bg-accent/15 text-foreground",
    },
    {
      id: "error",
      label: "ERROR",
      count: counts.error,
      dot: LEVEL_STYLES.error.dot,
      activeClass: LEVEL_STYLES.error.pillActive,
    },
    {
      id: "warn",
      label: "WARN",
      count: counts.warn,
      dot: LEVEL_STYLES.warn.dot,
      activeClass: LEVEL_STYLES.warn.pillActive,
    },
    {
      id: "info",
      label: "INFO",
      count: counts.info,
      dot: LEVEL_STYLES.info.dot,
      activeClass: LEVEL_STYLES.info.pillActive,
    },
    {
      id: "debug",
      label: "DEBUG",
      count: counts.debug,
      dot: LEVEL_STYLES.debug.dot,
      activeClass: LEVEL_STYLES.debug.pillActive,
    },
  ]

  return (
    <>
      <header className="flex flex-wrap items-center gap-2 border-b bg-panel px-3 py-1.5">
        <span className="shrink-0 rounded-[3px] bg-raised px-1.5 py-0.5 font-mono text-micro text-muted-foreground tabular-nums">
          {filtered.length}/{entries.length}
        </span>

        {/* Level filter pills */}
        <Segmented<FilterLevel>
          value={filter}
          className="flex flex-wrap items-center gap-1"
        >
          {filterPills.map((pill) => (
            <SegmentedItem
              key={pill.id}
              value={pill.id}
              plain
              data-ui="control"
              data-log-filter={pill.id}
              className={(pressed) =>
                cn(
                  "inline-flex h-[calc(var(--control-h)+2px)] items-center gap-1.5 rounded-[4px] border px-2 font-mono text-ui-sm transition-colors",
                  pressed
                    ? pill.activeClass
                    : "border-transparent bg-raised/60 text-muted-foreground hover:bg-raised hover:text-foreground"
                )
              }
              onClick={() => setFilter(pill.id)}
            >
              {pill.dot ? (
                <span
                  className={cn("size-1.5 shrink-0 rounded-full", pill.dot)}
                />
              ) : null}
              <span>{pill.label}</span>
              <span className="text-micro tabular-nums opacity-80">
                {pill.count}
              </span>
            </SegmentedItem>
          ))}
        </Segmented>

        <div className="min-w-2 flex-1" />

        {/* Search box */}
        <div className="relative w-52 shrink-0">
          <SearchIcon className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <input
            type="text"
            value={query}
            placeholder={t("log.search")}
            onChange={(ev) => setQuery(ev.target.value)}
            className={cn(
              "h-[calc(var(--control-h)+2px)] w-full rounded-[4px] border border-input bg-background pr-6 pl-7 text-ui-sm text-foreground outline-none placeholder:text-muted-foreground",
              FOCUS_RING
            )}
          />
          {query ? (
            <button
              type="button"
              tabIndex={0}
              aria-label={t("a11y.clear_search")}
              title={t("a11y.clear_search")}
              className="absolute top-1/2 right-1.5 -translate-y-1/2 text-muted-foreground hover:text-foreground"
              onClick={() => setQuery("")}
            >
              <XIcon className="size-3" />
            </button>
          ) : null}
        </div>

        {/* Actions */}
        <div className="flex shrink-0 items-center gap-1">
          <Button
            data-ui="control"
            size="xs"
            variant={autoScroll ? "secondary" : "ghost"}
            aria-pressed={autoScroll}
            title={t("log.autoscroll")}
            className="h-[calc(var(--control-h)+2px)] gap-1 px-2 text-ui-sm"
            onClick={() => setAutoScroll((v) => !v)}
          >
            <ArrowDownToLineIcon className="size-3" />
            <span className="hidden sm:inline">{t("log.autoscroll")}</span>
          </Button>
          <Button
            data-ui="control"
            size="xs"
            variant="ghost"
            disabled={filtered.length === 0}
            title={copiedAll ? t("log.copied") : t("log.copy")}
            className="h-[calc(var(--control-h)+2px)] gap-1 px-2 text-ui-sm"
            onClick={copyFiltered}
          >
            {copiedAll ? (
              <CheckIcon className="size-3 text-ok" />
            ) : (
              <CopyIcon className="size-3" />
            )}
            <span className="hidden sm:inline">
              {copiedAll ? t("log.copied") : t("log.copy")}
            </span>
          </Button>
          <Button
            data-ui="control"
            size="xs"
            variant="ghost"
            disabled={entries.length === 0}
            title={t("log.clear")}
            className="h-[calc(var(--control-h)+2px)] gap-1 px-2 text-ui-sm"
            onClick={handleClear}
          >
            <Trash2Icon className="size-3" />
            <span className="hidden sm:inline">{t("log.clear")}</span>
          </Button>
          <Button
            data-ui="control"
            size="xs"
            variant="outline"
            title={
              logPath
                ? `${t("log.open_folder")}\n${logPath}`
                : t("log.open_folder")
            }
            className="h-[calc(var(--control-h)+2px)] gap-1 px-2 text-ui-sm"
            onClick={() => {
              void invoke("open_log_dir").catch(() => undefined)
            }}
          >
            <FolderOpenIcon className="size-3" />
            <span className="hidden sm:inline">{t("log.open_folder")}</span>
          </Button>
        </div>
      </header>

      {/* Log stream */}
      {filtered.length === 0 ? (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 text-muted-foreground">
          <ScrollTextIcon className="size-7 opacity-40" />
          <p className="text-ui">{t("log.empty")}</p>
        </div>
      ) : (
        <div
          ref={scrollerRef}
          data-scroll
          className="min-h-0 flex-1 overflow-y-auto font-mono text-ui leading-relaxed tabular-nums select-text"
          onScroll={(ev) => {
            const el = ev.currentTarget
            const nearBottom =
              el.scrollHeight - el.scrollTop - el.clientHeight < 28
            if (!nearBottom && autoScroll) {
              setAutoScroll(false)
            } else if (nearBottom && !autoScroll) {
              setAutoScroll(true)
            }
          }}
        >
          {filtered.map((entry) => (
            <LogRow
              key={entry.seq}
              entry={entry}
              copied={copiedSeq === entry.seq}
              copyLabel={copyLabel}
              copiedLabel={copiedLabel}
              onCopy={copyOne}
            />
          ))}
        </div>
      )}

      {/* Subtle footer showing active log folder path */}
      {logPath ? (
        <footer className="flex h-6 shrink-0 items-center justify-between border-t bg-panel px-3 font-mono text-ui-sm text-muted-foreground">
          <span className="truncate" title={logPath}>
            {logPath}
          </span>
        </footer>
      ) : null}
    </>
  )
}

interface LogRowProps {
  entry: LogEntry
  copied: boolean
  copyLabel: string
  copiedLabel: string
  onCopy: (entry: LogEntry) => void
}

/** One log line; redraws only when its own entry or copy state changes. */
const LogRow = memo(function LogRow({
  entry,
  copied,
  copyLabel,
  copiedLabel,
  onCopy,
}: LogRowProps) {
  const lvl = normalizeLevel(entry.level)
  const style = LEVEL_STYLES[lvl]
  return (
    <div
      data-log-entry={lvl}
      className={cn(
        "group flex items-start gap-2 border-b border-border/35 px-3 py-1 transition-colors",
        style.row
      )}
    >
      <span className="w-[82px] shrink-0 text-ui-sm text-muted-foreground">
        {entry.time}
      </span>
      <span
        className={cn(
          "mt-[2px] inline-flex h-[16px] w-[36px] shrink-0 items-center justify-center rounded-[3px] border text-micro leading-none tracking-wide",
          style.badge
        )}
      >
        {style.short}
      </span>
      <span
        title={entry.target}
        className="mt-[1px] max-w-[168px] shrink-0 truncate rounded-[3px] bg-raised/80 px-1.5 text-ui-sm text-muted-foreground"
      >
        {shortTarget(entry.target)}
      </span>
      <span
        className={cn(
          "min-w-0 flex-1 break-words whitespace-pre-wrap",
          style.message
        )}
      >
        {entry.message}
      </span>
      <button
        type="button"
        tabIndex={0}
        data-ui="control"
        title={copied ? copiedLabel : copyLabel}
        className="invisible mt-[1px] inline-flex size-5 shrink-0 items-center justify-center rounded-[3px] text-muted-foreground group-hover:visible hover:bg-panel hover:text-foreground"
        onClick={() => onCopy(entry)}
      >
        {copied ? (
          <CheckIcon className="size-3 text-ok" />
        ) : (
          <CopyIcon className="size-3" />
        )}
      </button>
    </div>
  )
})
