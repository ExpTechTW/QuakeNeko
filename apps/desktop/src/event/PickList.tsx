import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import type { EventView, Nslc } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { localClock, parseNslc } from "./format.ts"

export function PickList({
  picks,
  t,
  locked = false,
  onDelete,
}: {
  picks: EventView["picks"]
  t: (key: string) => string
  locked?: boolean
  onDelete: (nslc: Nslc, phase: "P" | "S") => void
}) {
  const { offsetSeconds } = useTimeZone()
  if (picks.length === 0) {
    return null
  }
  const stations = new Set(
    picks.map((pick) => {
      const nslc = parseNslc(pick.nslc)
      return nslc ? `${nslc.net}.${nslc.sta}` : pick.nslc
    })
  )
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <p data-pick-count data-ui="label" className="text-xs text-muted-foreground">
        {fill(t("inspector.pick_count"), {
          picks: String(picks.length),
          stations: String(stations.size),
        })}
      </p>
      <ul data-pick-list className="max-h-52 min-w-0 overflow-y-auto">
        {picks.map((pick, index) => (
          <PickRow
            key={index}
            pick={pick}
            offsetSeconds={offsetSeconds}
            t={t}
            locked={locked}
            onDelete={onDelete}
          />
        ))}
      </ul>
    </div>
  )
}

function PickRow({
  pick,
  offsetSeconds,
  t,
  locked,
  onDelete,
}: {
  pick: EventView["picks"][number]
  offsetSeconds: number
  t: (key: string) => string
  locked: boolean
  onDelete: (nslc: Nslc, phase: "P" | "S") => void
}) {
  const nslc = parseNslc(pick.nslc)
  const phase = pick.phase === "P" || pick.phase === "S" ? pick.phase : null
  const polarityWord =
    pick.polarity.toLowerCase() === "up" || pick.polarity.toLowerCase() === "down"
      ? pick.polarity
      : null
  const polarityArrow = polarityWord
    ? polarityWord.toLowerCase() === "down"
      ? "↓"
      : "↑"
    : null
  const automatic = pick.source !== "manual"
  const clock = localClock(pick.time, offsetSeconds)
  return (
    <li
      data-pick-row
      className="grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-center gap-1 border-b py-1"
    >
      <span
        data-ui="label"
        className="flex min-w-0 flex-wrap items-center gap-x-1.5 text-xs"
      >
        <span className="shrink-0 font-medium">{nslc?.sta ?? pick.nslc}</span>
        <span className="shrink-0">{pick.phase}</span>
        <span className="shrink-0 font-mono tabular-nums whitespace-nowrap">
          {clock}
        </span>
        <span className="shrink-0 font-mono tabular-nums text-muted-foreground">
          {pick.weight}
        </span>
        {polarityArrow && polarityWord ? (
          <span data-polarity title={polarityWord} className="shrink-0">
            {polarityArrow}
          </span>
        ) : null}
        {automatic ? (
          <span
            data-pick-auto
            className="shrink-0 rounded bg-muted px-1 text-[10px] leading-4 text-muted-foreground"
          >
            {t("inspector.pick_auto")}
          </span>
        ) : null}
      </span>
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        data-ui="control"
        data-pick-delete
        className="shrink-0"
        aria-label={t("inspector.pick_delete")}
        title={locked ? t("event.busy") : t("inspector.pick_delete")}
        disabled={locked || nslc === null || phase === null}
        onClick={() => {
          if (nslc && phase) {
            onDelete(nslc, phase)
          }
        }}
      >
        ✕
      </Button>
    </li>
  )
}
