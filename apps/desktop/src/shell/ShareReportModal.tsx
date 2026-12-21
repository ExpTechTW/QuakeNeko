import type { EventView, ReportTheme } from "@/engine/client.ts"
import { originTime, preferredMagnitude } from "@/event/format.ts"
import { useEngine, useLocale, useSessionSelector } from "@/state/provider.tsx"
import { ShareImageModal } from "./ShareImageModal.tsx"

function buildDefaultFileName(
  event: EventView | null,
  theme: ReportTheme,
  offsetSeconds: number
): string {
  const origin = event?.origin
  const parts = ["QuakeNeko"]
  if (origin && origin.time !== null && Number.isFinite(origin.time)) {
    const stamp = originTime(origin.time, offsetSeconds)
      .slice(0, 19)
      .replaceAll("-", "")
      .replaceAll(":", "")
      .replace(" ", "_")
    if (/^\d{8}_\d{6}$/.test(stamp)) {
      parts.push(stamp)
    }
  }
  const mag = event ? preferredMagnitude(event.magnitudes) : null
  if (mag) {
    const cleanType = mag.mag_type.replace(/[^A-Za-z0-9]/g, "")
    parts.push(`${cleanType}${mag.value.toFixed(1)}`)
  }
  parts.push(theme)
  return `${parts.join("_")}.png`
}

/**
 * The location report's share dialog (ShareImageModal): the engine draws
 * the current event's report. `waitAutoId` holds the draw until that
 * automatic event is open and located.
 */
export function ShareReportModal({ waitAutoId }: { waitAutoId?: string }) {
  const { t } = useLocale()
  const engine = useEngine()
  const event = useSessionSelector((state) => state.event)
  const ready =
    !waitAutoId || (event?.auto_id === waitAutoId && event.origin !== null)

  return (
    <ShareImageModal
      kind="share_report"
      title={t("share.title")}
      hint={t("share.hint")}
      rendering={t("share.rendering")}
      copiedNotice={t("share.copied_notice")}
      savedNotice={t("share.saved_notice")}
      ready={ready}
      drawKey={String(event?.revision ?? "")}
      render={(theme, tzOffsetSecs) =>
        engine.renderReportPng(theme, tzOffsetSecs)
      }
      save={(theme, tzOffsetSecs) =>
        engine.saveReportPng(
          theme,
          tzOffsetSecs,
          buildDefaultFileName(event, theme, tzOffsetSecs)
        )
      }
    />
  )
}
