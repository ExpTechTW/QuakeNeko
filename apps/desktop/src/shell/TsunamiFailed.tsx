import { fill } from "@/i18n/index.ts"
import { useLocale } from "@/state/provider.tsx"
import { ModalShell } from "./ModalShell.tsx"

/** Why the tsunami window did not open for an event. */
export function TsunamiFailed({ reason }: { reason: string }) {
  const { t } = useLocale()
  const text =
    reason === "unknown_event"
      ? t("tsunami.open_unknown_event")
      : reason === "no_location"
        ? t("tsunami.locate_first")
        : fill(t("tsunami.open_failed"), { message: reason })
  return (
    <ModalShell kind="tsunami_failed" title={t("tsunami.title")}>
      <p role="alert">{text}</p>
    </ModalShell>
  )
}
