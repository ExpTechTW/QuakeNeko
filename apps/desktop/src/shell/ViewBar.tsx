import { Button } from "@/components/ui/button.tsx"
import { translate, type Locale } from "@/i18n/index.ts"

export type StageView = "waves" | "helicorder" | "map"

export function ViewBar({
  locale,
  view,
  onView,
}: {
  locale: Locale
  view: StageView
  onView: (view: StageView) => void
}) {
  const t = (key: string) => translate(locale, key)
  return (
    <div className="flex h-8 shrink-0 items-center gap-1 border-b px-2">
      <Button
        data-ui="control"
        size="xs"
        variant={view === "waves" ? "secondary" : "ghost"}
        aria-pressed={view === "waves"}
        onClick={() => onView("waves")}
      >
        {t("panel.waves")}
      </Button>
      <Button
        data-ui="control"
        size="xs"
        variant={view === "helicorder" ? "secondary" : "ghost"}
        aria-pressed={view === "helicorder"}
        onClick={() => onView("helicorder")}
      >
        {t("panel.helicorder")}
      </Button>
      <Button
        data-ui="control"
        size="xs"
        variant={view === "map" ? "secondary" : "ghost"}
        aria-pressed={view === "map"}
        onClick={() => onView("map")}
      >
        {t("panel.map")}
      </Button>
    </div>
  )
}
