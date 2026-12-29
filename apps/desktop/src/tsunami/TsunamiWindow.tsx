import { useCallback, useEffect, useMemo, useState } from "react"
import { isTauri } from "@tauri-apps/api/core"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { PanelLeftIcon, TriangleAlertIcon } from "lucide-react"

import { useResolvedTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Dialog, DialogTitle } from "@/components/ui/dialog.tsx"
import { Tabs, TabsPanel } from "@/components/ui/tabs.tsx"
import type { EngineClient } from "@/engine/client.ts"
import type { TsunamiDataView, TsunamiRequest } from "@/engine/tsunami.ts"
import { fill, translate } from "@/i18n/index.ts"
import { progressPercent } from "@/shell/job.ts"
import { useGeneral } from "@/state/config.ts"
import { LocaleContext, type LocaleState } from "@/state/contexts.ts"
import { useSetGeneral } from "@/state/prefs.ts"
import { cn } from "cn"
import { ResultPanel } from "./ResultPanel.tsx"
import { RunStatus } from "./RunStatus.tsx"
import { SetupForm } from "./SetupForm.tsx"
import { ShareTsunami } from "./ShareTsunami.tsx"
import { Stage } from "./Stage.tsx"
import { activeTab, isBusy, isEditable, runOf, type Tab } from "./tabs.ts"
import { tabName, TabStrip } from "./TabStrip.tsx"
import type { TextContext } from "./text.ts"
import { useResolution, useTsunami } from "./useTsunami.ts"

/** Asks before something that stops a run. */
function ConfirmDialog({
  title,
  body,
  action,
  onAnswer,
}: {
  title: string
  body: string
  action: string
  onAnswer: (yes: boolean) => void
}) {
  const t = useT()
  return (
    <Dialog
      data-modal="tsunami_confirm"
      onOpenChange={(open) => {
        if (!open) {
          onAnswer(false)
        }
      }}
    >
      <DialogTitle>{title}</DialogTitle>
      <p className="mt-2 text-ui-sm text-muted-foreground">{body}</p>
      <div className="mt-3 flex justify-end gap-2">
        <Button
          variant="outline"
          size="sm"
          data-confirm="no"
          onClick={() => onAnswer(false)}
        >
          {t("tsunami.keep_running")}
        </Button>
        <Button size="sm" data-confirm="yes" onClick={() => onAnswer(true)}>
          {action}
        </Button>
      </div>
    </Dialog>
  )
}

function useT(): (key: string) => string {
  const { locale } = useGeneral()
  return useCallback((key: string) => translate(locale, key), [locale])
}

/**
 * Sea floor, plates, tide stations and coast: said while they load and when
 * some are not there. Only without the sea floor nothing can be simulated.
 */
function DataLine({ data }: { data: TsunamiDataView | null }) {
  const t = useT()
  if (
    data === null ||
    data.state === "idle" ||
    (data.state === "ready" && data.error === null)
  ) {
    return null
  }
  const percent = progressPercent(data.done, data.total)
  return (
    <span
      data-tsunami-data={data.state}
      title={data.error ?? undefined}
      className={cn(
        "shrink-0",
        data.state === "loading" ? "text-muted-foreground" : "text-warn"
      )}
    >
      {data.state === "loading"
        ? `${t("tsunami.data_loading")}${percent === null ? "" : ` ${percent}%`}`
        : t(
            data.state === "failed"
              ? "tsunami.data_failed"
              : "tsunami.data_partial"
          )}
    </span>
  )
}

/** The window's page (docs/DESIGN.md, "Tsunami window"): a tab per simulation. */
export function TsunamiWindow({
  engine,
  request,
}: {
  engine: EngineClient
  /** What the first tab is filled with; null for a blank one. */
  request: TsunamiRequest | null
}) {
  const { locale } = useGeneral()
  const setGeneral = useSetGeneral()
  const t = useT()
  const localeState = useMemo<LocaleState>(
    () => ({
      locale,
      setLocale: (next) => setGeneral({ locale: next }),
      t,
    }),
    [locale, setGeneral, t]
  )
  return (
    <LocaleContext value={localeState}>
      <Page engine={engine} request={request} />
    </LocaleContext>
  )
}

function Page({
  engine,
  request,
}: {
  engine: EngineClient
  request: TsunamiRequest | null
}) {
  const t = useT()
  const { locale } = useGeneral()
  const { offsetSeconds } = useTimeZone()
  const theme = useResolvedTheme()
  const sims = useTsunami(engine, request)
  const { state, runs, byId, data, catalog, look } = sims
  const tab = activeTab(state)
  const run = runOf(tab, byId)
  const { resolution, invalid } = useResolution(
    engine,
    tab,
    runs,
    data?.state === "ready"
  )
  const [formOpen, setFormOpen] = useState(true)
  const [panelOpen, setPanelOpen] = useState(true)
  /** The key of the tab that asks before it closes. */
  const [asking, setAsking] = useState<number | null>(null)
  const [sharing, setSharing] = useState(false)

  const title = t("tsunami.title")
  useEffect(() => {
    document.title = title
    if (isTauri()) {
      void getCurrentWindow()
        .setTitle(`QuakeNeko — ${title}`)
        .catch(() => undefined)
    }
  }, [title])

  const text = useMemo<TextContext>(
    () => ({ t, locale, offsetSeconds, catalog }),
    [t, locale, offsetSeconds, catalog]
  )
  const { outcome } = tab
  const editable = isEditable(tab, run)
  // A run keeps the values it was started with, which its outcome repeats.
  const setup = outcome?.setup ?? resolution?.setup ?? null

  const goesOn = (other: Tab) => isBusy(other, runOf(other, byId))
  const askClose = (closed: Tab) => {
    if (goesOn(closed)) {
      setAsking(closed.key)
    } else {
      sims.close(closed.key)
    }
  }
  const asked = state.tabs.find((other) => other.key === asking)
  // Its run ended meanwhile: there is nothing to stop any more.
  if (asking !== null && (asked === undefined || !goesOn(asked))) {
    setAsking(null)
  }
  const onView = useCallback(
    (patch: Parameters<typeof look>[1]) => look(tab.key, patch),
    [look, tab.key]
  )

  return (
    <Tabs
      value={tab.key}
      onValueChange={(key: number) => sims.select(key)}
      data-tsunami-window
      className="flex h-svh flex-col overflow-hidden bg-background text-ui text-foreground"
    >
      <div className="flex shrink-0">
        <Button
          size="icon"
          variant="ghost"
          data-tsunami-form-toggle
          aria-expanded={formOpen}
          aria-label={t(formOpen ? "tsunami.form_fold" : "tsunami.form_unfold")}
          title={t(formOpen ? "tsunami.form_fold" : "tsunami.form_unfold")}
          className="h-[calc(var(--toolbar-h)+2px)] w-8 rounded-none border-0 border-b border-b-border bg-panel"
          onClick={() => setFormOpen(!formOpen)}
        >
          <PanelLeftIcon />
        </Button>
        <div className="min-w-0 flex-1">
          <TabStrip
            tabs={state.tabs}
            runs={byId}
            onAdd={sims.add}
            onClose={askClose}
          />
        </div>
      </div>
      <TabsPanel value={tab.key} className="flex min-h-0 flex-1 outline-none">
        {formOpen ? (
          <aside
            aria-label={t("tsunami.form")}
            className="flex w-[300px] shrink-0 flex-col border-r min-[1100px]:w-[348px]"
          >
            <SetupForm
              key={tab.key}
              draft={tab.draft}
              setup={setup}
              resolution={resolution}
              invalid={invalid}
              catalog={catalog}
              text={text}
              locked={!editable && !tab.starting}
              starting={tab.starting}
              failure={tab.failure}
              noData={data?.state === "failed"}
              onEdit={(draft) => sims.edit(tab.key, draft)}
              onStart={() => sims.start(tab.key)}
              onCopy={() => sims.copy(tab.key)}
            />
          </aside>
        ) : null}
        <main className="flex min-w-0 flex-1 flex-col">
          <RunStatus
            run={run}
            outcome={outcome}
            duration={setup?.duration_s ?? null}
            onCancel={() => {
              if (tab.run !== null) {
                sims.cancel(tab.run)
              }
            }}
            onShare={() => setSharing(true)}
          />
          <Stage
            tab={tab}
            run={run}
            setup={setup}
            outcome={outcome}
            client={engine.tsunami}
            cache={sims.cache}
            catalog={catalog}
            theme={theme}
            offsetSeconds={offsetSeconds}
            onView={onView}
          />
          <ResultPanel
            outcome={outcome}
            setup={setup}
            panel={tab.view.panel}
            open={panelOpen}
            text={text}
            theme={theme}
            onPanel={(panel) => onView({ panel })}
            onOpen={setPanelOpen}
          />
        </main>
      </TabsPanel>
      <footer className="flex shrink-0 items-center justify-between gap-3 border-t bg-panel px-3 py-1 text-ui-sm">
        <span
          data-tsunami-disclaimer
          className="flex min-w-0 items-center gap-1.5"
        >
          <TriangleAlertIcon
            aria-hidden="true"
            className="size-3 shrink-0 text-warn"
          />
          {t("tsunami.disclaimer")}
        </span>
        <DataLine data={data} />
      </footer>

      {asked !== undefined ? (
        <ConfirmDialog
          title={fill(t("tsunami.close_tab_title"), {
            name: tabName(asked, t),
          })}
          body={t("tsunami.close_tab_body")}
          action={t("tsunami.close_tab_yes")}
          onAnswer={(yes) => {
            setAsking(null)
            if (yes) {
              sims.close(asked.key)
            }
          }}
        />
      ) : null}
      {sims.closing !== null ? (
        <ConfirmDialog
          title={t("tsunami.close_window_title")}
          body={fill(t("tsunami.close_window_body"), {
            n: String(sims.closing),
          })}
          action={t("tsunami.close_window_yes")}
          onAnswer={sims.answerClosing}
        />
      ) : null}
      {sharing && outcome !== null ? (
        <ShareTsunami
          client={engine.tsunami}
          run={outcome.id}
          name={tabName(tab, t)}
          onClose={() => setSharing(false)}
        />
      ) : null}
    </Tabs>
  )
}
