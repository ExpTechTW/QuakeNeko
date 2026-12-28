import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
} from "react"
import { invoke } from "@tauri-apps/api/core"
import { CheckIcon, CopyIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { fill, translate, type Locale } from "@/i18n/index.ts"
import {
  MONO_CHAR_EM,
  clockLabel,
  linearTicks,
  placeHorizontal,
  timeTicks,
} from "@/lib/chartAxis.ts"
import { uiFontPx } from "@/lib/uiFont.ts"
import { visibleInterval } from "@/lib/visibility.ts"
import {
  formatMemory,
  memoryRows,
  memoryText,
  peakTime,
  stretches,
  type MemoryReport,
  type MemoryRow,
} from "@/shell/memoryView.ts"
import { cn } from "cn"

const POLL_MS = 2000

type Texts = (key: string, values?: Record<string, string>) => string

/**
 * The log window's memory page: what the app takes, now and at its highest,
 * and what it goes to (docs/DESIGN.md, "Log window").
 */
export function MemoryPage({ locale }: { locale: Locale }) {
  const { offsetSeconds } = useTimeZone()
  const t = useMemo<Texts>(
    () => (key, values) =>
      values ? fill(translate(locale, key), values) : translate(locale, key),
    [locale]
  )
  const [report, setReport] = useState<MemoryReport | null>(null)
  const [failed, setFailed] = useState(false)
  const [copied, setCopied] = useState(false)
  const copyTimer = useRef(0)

  useEffect(() => {
    let active = true
    let waiting = false
    const read = () => {
      // A busy engine takes up to a second to be given up on.
      if (waiting) {
        return
      }
      waiting = true
      void invoke<MemoryReport>("memory_report")
        .then((next) => {
          if (active) {
            setReport(next)
            setFailed(false)
          }
        })
        .catch(() => {
          if (active) {
            setFailed(true)
          }
        })
        .finally(() => {
          waiting = false
        })
    }
    read()
    const stop = visibleInterval(read, POLL_MS)
    return () => {
      active = false
      stop()
      window.clearTimeout(copyTimer.current)
    }
  }, [])

  const rows = useMemo(() => report && memoryRows(report, t), [report, t])

  if (!report || !rows) {
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center text-ui text-muted-foreground">
        {t(failed ? "memory.failed" : "memory.reading")}
      </div>
    )
  }

  const copy = () => {
    if (!navigator.clipboard) {
      return
    }
    void navigator.clipboard
      .writeText(memoryText(report, rows, offsetSeconds, t))
      .then(() => {
        setCopied(true)
        window.clearTimeout(copyTimer.current)
        copyTimer.current = window.setTimeout(() => setCopied(false), 1500)
      })
      .catch(() => undefined)
  }

  return (
    <div
      data-memory-page
      data-scroll
      className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3 select-text"
    >
      <div className="flex flex-wrap items-end gap-x-8 gap-y-2">
        <Figure
          id="now"
          label={t("memory.now")}
          value={formatMemory(report.now.process)}
        />
        <Figure
          id="peak"
          label={`${t("memory.peak")} · ${peakTime(report, offsetSeconds)}`}
          value={formatMemory(report.peak.process)}
        />
        {report.machine === null ? null : (
          <Figure
            id="machine"
            label={t("memory.machine")}
            value={formatMemory(report.machine)}
          />
        )}
        <div className="flex-1" />
        <Button
          data-ui="control"
          size="xs"
          variant="ghost"
          className="gap-1 px-2 text-ui-sm"
          onClick={copy}
        >
          {copied ? (
            <CheckIcon className="size-3 text-ok" />
          ) : (
            <CopyIcon className="size-3" />
          )}
          {t(copied ? "log.copied" : "memory.copy")}
        </Button>
      </div>

      <Timeline report={report} offsetSeconds={offsetSeconds} t={t} />

      <table className="w-full border-collapse text-left text-ui">
        <thead>
          <tr className="border-b text-ui-sm text-muted-foreground">
            <th className="py-1 pr-3 font-medium">{t("memory.column.item")}</th>
            <th className="w-[1%] py-1 pr-3 text-right font-medium whitespace-nowrap">
              {t("memory.now")}
            </th>
            <th className="w-[22%] py-1 pr-3 font-medium">
              {t("memory.column.share")}
            </th>
            <th className="w-[1%] py-1 text-right font-medium whitespace-nowrap">
              {t("memory.peak")}
            </th>
          </tr>
        </thead>
        <tbody>
          {rows.counted.map((row) => (
            <Row key={row.id} row={row} whole={report.now.process} />
          ))}
          <tr className="border-b border-foreground/30 font-medium">
            <th className="py-1 pr-3 font-medium">{t("memory.process")}</th>
            <Size bytes={report.now.process} className="pr-3" />
            <td />
            <Size bytes={report.peak.process} />
          </tr>
          {rows.beside.length > 0 ? (
            <tr>
              <td colSpan={4} className="pt-3 pb-1">
                <SectionLabel as="span">{t("memory.beside")}</SectionLabel>
              </td>
            </tr>
          ) : null}
          {rows.beside.map((row) => (
            <Row key={row.id} row={row} whole={null} />
          ))}
        </tbody>
      </table>
    </div>
  )
}

function Figure({
  id,
  label,
  value,
}: {
  id: string
  label: string
  value: string
}) {
  return (
    <div data-memory-figure={id}>
      <SectionLabel>{label}</SectionLabel>
      <p className="font-mono text-ui-lg font-medium tabular-nums">{value}</p>
    </div>
  )
}

function Size({
  bytes,
  className,
}: {
  bytes: number | null
  className?: string
}) {
  return (
    <td
      className={cn(
        "py-1 text-right font-mono whitespace-nowrap tabular-nums",
        className
      )}
    >
      {bytes === null ? "—" : formatMemory(bytes)}
    </td>
  )
}

/** One purpose. `whole` is what the bar is a part of; null draws none. */
function Row({ row, whole }: { row: MemoryRow; whole: number | null }) {
  const part = whole ? (row.now ?? 0) / whole : 0
  const share = Math.max(0, Math.min(1, part))
  return (
    <tr
      data-memory-row={row.id}
      className={cn("border-b align-top", row.part && "text-muted-foreground")}
    >
      <th className={cn("py-1 pr-3 font-normal", row.part && "pl-4")}>
        {row.label}
        {row.detail ? (
          <span className="block text-ui-sm text-muted-foreground">
            {row.detail}
          </span>
        ) : null}
      </th>
      <Size bytes={row.now} className="pr-3" />
      <td className="py-1 pr-3">
        {whole === null ? null : (
          <span className="flex items-center gap-2">
            <span className="h-2 flex-1 rounded-[2px] bg-raised">
              <span
                className={cn(
                  "block h-full rounded-[2px]",
                  row.part ? "bg-muted-foreground/60" : "bg-foreground/70"
                )}
                style={{ width: `${share * 100}%` }}
              />
            </span>
            <span className="w-9 text-right font-mono text-ui-sm tabular-nums">
              {row.now === null ? "—" : `${Math.round(share * 100)}%`}
            </span>
          </span>
        )}
      </td>
      <Size bytes={row.peak} />
    </tr>
  )
}

const CHART_H = 150
const PAD = { top: 10, right: 12, bottom: 32, left: 56 }

/**
 * What the app took over the last hours, and what of it the program held.
 * A line that keeps rising after the work is over is a leak; the space
 * between the two lines is not.
 */
function Timeline({
  report,
  offsetSeconds,
  t,
}: {
  report: MemoryReport
  offsetSeconds: number
  t: Texts
}) {
  const box = useRef<HTMLDivElement>(null)
  const [width, setWidth] = useState(0)
  /** The time the readout stands at; null reads the newest. */
  const [cursor, setCursor] = useState<number | null>(null)

  useEffect(() => {
    const el = box.current
    if (!el) {
      return
    }
    const observer = new ResizeObserver(() => setWidth(el.clientWidth))
    observer.observe(el)
    setWidth(el.clientWidth)
    return () => observer.disconnect()
  }, [])

  const runs = useMemo(() => stretches(report), [report])
  const points = runs.flat()
  const newest = report.now.at
  // A minute at least, so the first readings are not one tick apart.
  const t0 = Math.min(points[0]?.[0] ?? newest, newest - 60)
  const top = Math.max(report.peak.process, ...points.map((p) => p[1])) * 1.08
  const plotW = Math.max(0, width - PAD.left - PAD.right)
  const plotH = CHART_H - PAD.top - PAD.bottom
  const right = PAD.left + plotW
  const bottom = PAD.top + plotH
  const x = (at: number) => PAD.left + ((at - t0) / (newest - t0)) * plotW
  const y = (bytes: number) => bottom - (bytes / top) * plotH

  const unit = top >= 2 ** 30 ? 2 ** 30 : 2 ** 20
  const levels = linearTicks(0, top / unit, 4).ticks
  const charPx = uiFontPx("micro") * MONO_CHAR_EM
  const times = timeTicks(t0, newest, {
    lengthPx: plotW,
    offsetSeconds,
    charPx,
    // Room for the zone at the end of the axis.
    gapPx: 24,
  })
  const zoneW = (times.zone.length + 1) * charPx
  const labels = placeHorizontal(
    times.ticks.map((tick) => ({ x: x(tick.epoch), text: tick.label })),
    { left: PAD.left, right: right - zoneW, charPx }
  )

  const path = (of: 1 | 2) =>
    runs
      .map((run) => {
        const line = run.map(
          (p) => `${x(p[0]).toFixed(1)},${y(p[of]).toFixed(1)}`
        )
        return `M${line.join("L")}`
      })
      .join("")
  const area = runs
    .map((run) => {
      const first = run[0]
      const last = run[run.length - 1]
      return first && last
        ? `M${x(first[0]).toFixed(1)},${bottom}L${run
            .map((p) => `${x(p[0]).toFixed(1)},${y(p[1]).toFixed(1)}`)
            .join("L")}L${x(last[0]).toFixed(1)},${bottom}Z`
        : ""
    })
    .join("")

  const nearest = (at: number) =>
    points.reduce(
      (best, p, i) =>
        Math.abs(p[0] - at) < Math.abs((points[best]?.[0] ?? 0) - at)
          ? i
          : best,
      0
    )
  const index = cursor === null ? points.length - 1 : nearest(cursor)
  const shown = points[index]
  const high = report.peak
  const highShown = high.at >= t0

  const follow = (event: PointerEvent<SVGSVGElement>) => {
    const px = event.clientX - event.currentTarget.getBoundingClientRect().left
    setCursor(t0 + ((px - PAD.left) / Math.max(1, plotW)) * (newest - t0))
  }
  const step = (event: KeyboardEvent<SVGSVGElement>) => {
    const move = { ArrowLeft: -1, ArrowRight: 1 }[event.key]
    if (move === undefined) {
      return
    }
    event.preventDefault()
    const to = points[Math.min(points.length - 1, Math.max(0, index + move))]
    setCursor(to?.[0] ?? null)
  }

  return (
    <section className="rounded-[3px] border bg-panel p-2">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-1 text-ui-sm">
        <SectionLabel as="span">{t("memory.timeline")}</SectionLabel>
        <div className="flex-1" />
        {shown ? (
          <span
            data-memory-readout
            className="flex flex-wrap items-center gap-x-4 font-mono tabular-nums"
          >
            <span className="text-muted-foreground">
              {clockLabel(shown[0], offsetSeconds, 1)}
            </span>
            <Key className="h-0.5 bg-foreground" label={t("memory.process")}>
              {formatMemory(shown[1])}
            </Key>
            <Key className="h-0.5 bg-muted-foreground" label={t("memory.live")}>
              {formatMemory(shown[2])}
            </Key>
          </span>
        ) : null}
      </div>
      <div ref={box}>
        <svg
          data-memory-timeline
          role="slider"
          aria-label={t("memory.timeline")}
          aria-valuemin={0}
          aria-valuemax={Math.max(0, points.length - 1)}
          aria-valuenow={index}
          aria-valuetext={
            shown &&
            `${clockLabel(shown[0], offsetSeconds, 1)}, ${t("memory.process")} ${formatMemory(shown[1])}, ${t("memory.live")} ${formatMemory(shown[2])}`
          }
          tabIndex={0}
          width={width}
          height={CHART_H}
          className={cn("block rounded-[3px]", FOCUS_RING)}
          onPointerMove={follow}
          onPointerLeave={() => setCursor(null)}
          onKeyDown={step}
          onBlur={() => setCursor(null)}
        >
          {levels.map((tick) => (
            <g key={tick.value}>
              <line
                x1={PAD.left}
                x2={right}
                y1={y(tick.value * unit)}
                y2={y(tick.value * unit)}
                className={
                  tick.value === 0 ? "stroke-chart-axis" : "stroke-chart-grid"
                }
              />
              <text
                x={PAD.left - 6}
                y={y(tick.value * unit)}
                textAnchor="end"
                dominantBaseline="central"
                className="fill-muted-foreground font-mono text-micro"
              >
                {`${tick.label} ${unit === 2 ** 30 ? "GB" : "MB"}`}
              </text>
            </g>
          ))}
          {labels.map((label) => (
            <g key={label.x}>
              <line
                x1={label.x}
                x2={label.x}
                y1={bottom}
                y2={bottom + 4}
                className="stroke-chart-axis"
              />
              <text
                x={label.left}
                y={bottom + 16}
                className="fill-muted-foreground font-mono text-micro"
              >
                {label.text}
              </text>
            </g>
          ))}
          <text
            x={right}
            y={bottom + 16}
            textAnchor="end"
            className="fill-muted-foreground font-mono text-micro"
          >
            {times.zone}
          </text>
          <path d={area} className="fill-foreground/10" />
          <path
            d={path(2)}
            className="fill-none stroke-muted-foreground"
            strokeWidth={1.5}
          />
          <path
            d={path(1)}
            className="fill-none stroke-foreground"
            strokeWidth={2}
          />
          {cursor !== null && shown ? (
            <g>
              <line
                x1={x(shown[0])}
                x2={x(shown[0])}
                y1={PAD.top}
                y2={bottom}
                className="stroke-chart-axis"
              />
              <circle
                cx={x(shown[0])}
                cy={y(shown[1])}
                r={4}
                className="fill-foreground stroke-panel"
                strokeWidth={2}
              />
              <circle
                cx={x(shown[0])}
                cy={y(shown[2])}
                r={4}
                className="fill-muted-foreground stroke-panel"
                strokeWidth={2}
              />
            </g>
          ) : highShown ? (
            <circle
              cx={x(high.at)}
              cy={y(high.process)}
              r={4}
              className="fill-foreground stroke-panel"
              strokeWidth={2}
            >
              <title>
                {`${t("memory.peak")} ${formatMemory(high.process)} · ${clockLabel(high.at, offsetSeconds, 1)}`}
              </title>
            </circle>
          ) : null}
        </svg>
      </div>
      <p className="px-1 text-ui-sm text-muted-foreground">
        {t("memory.timeline.note")}
      </p>
    </section>
  )
}

/** A legend entry with its line key and the value under the readout. */
function Key({
  className,
  label,
  children,
}: {
  className: string
  label: string
  children: string
}) {
  return (
    <span className="flex items-center gap-1.5">
      <span className={cn("w-3.5", className)} />
      <span className="font-sans">{label}</span>
      <span>{children}</span>
    </span>
  )
}
