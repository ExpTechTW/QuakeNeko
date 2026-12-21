import type { IntensityScaleId } from "@/engine/client.ts"
import { ShareImageModal } from "@/shell/ShareImageModal.tsx"
import { useEngine, useLocale } from "@/state/provider.tsx"
import { intensityShareFileName } from "./intensityShare.ts"

/**
 * The 震度 map's share dialog (ShareImageModal): the engine draws the
 * stations' intensities over `[t0, t1]` on `scale`, the scale and window
 * the map showed when the dialog opened.
 */
export function ShareIntensityModal({
  scale,
  t0,
  t1,
}: {
  scale: IntensityScaleId
  t0: number
  t1: number
}) {
  const { t } = useLocale()
  const engine = useEngine()
  return (
    <ShareImageModal
      kind="share_intensity"
      title={t("map.share_title")}
      hint={t("map.share_hint")}
      rendering={t("map.share_rendering")}
      copiedNotice={t("map.share_copied_notice")}
      savedNotice={t("map.share_saved_notice")}
      drawKey={`${scale} ${t0} ${t1}`}
      render={(theme, tzOffsetSecs) =>
        engine.renderIntensityPng(theme, tzOffsetSecs, scale, t0, t1)
      }
      save={(theme, tzOffsetSecs) =>
        engine.saveIntensityPng(
          theme,
          tzOffsetSecs,
          scale,
          t0,
          t1,
          intensityShareFileName(t1, tzOffsetSecs)
        )
      }
    />
  )
}
