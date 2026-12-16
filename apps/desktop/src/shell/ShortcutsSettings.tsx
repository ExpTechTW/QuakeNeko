import { Fragment, useEffect, useMemo, useState, type ReactNode } from "react"
import { RotateCcwIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { fill } from "@/i18n/index.ts"
import {
  activeCombos,
  BINDINGS,
  comboCaps,
  findConflict,
  formatCombo,
  isCustomised,
  keybindingActions,
  recordCombo,
  useKeybindings,
  type BindingId,
} from "@/state/keybindings.ts"
import { isMac, keyCap, type ShortcutGroup } from "@/state/keys.ts"
import { useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"

const GROUPS: { id: ShortcutGroup; label: string }[] = [
  { id: "global", label: "keys.group_global" },
  { id: "wave", label: "keys.group_wave" },
  { id: "helicorder", label: "keys.group_helicorder" },
]

function Cap({ children }: { children: ReactNode }) {
  return (
    <kbd className="inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[3px] border bg-background px-1 font-mono text-[11px] leading-none">
      {children}
    </kbd>
  )
}

const FIXED_SHORTCUTS: {
  group: ShortcutGroup
  keys: string[][]
  label: string
}[] = [
  { group: "global", keys: [["Esc"]], label: "keys.escape" },
  { group: "wave", keys: [["0"], ["4"]], label: "keys.weight" },
]

/** Interactive shortcut editor embedded in Settings: click to record, single/all reset. */
export function ShortcutsSection() {
  const { t } = useLocale()
  const mac = isMac()
  const overrides = useKeybindings()
  const engine = useEngine()
  const keybindings = useMemo(() => keybindingActions(engine), [engine])
  const [recordingId, setRecordingId] = useState<BindingId | null>(null)
  const [conflict, setConflict] = useState<string | null>(null)
  const customCount = Object.keys(overrides).length

  useEffect(() => {
    if (!recordingId) {
      return undefined
    }
    const onKeyDown = (event: KeyboardEvent) => {
      event.preventDefault()
      event.stopPropagation()
      if (event.key === "Escape") {
        setRecordingId(null)
        setConflict(null)
        return
      }
      const combo = recordCombo(event)
      if (!combo) {
        return
      }
      const hit = findConflict(recordingId, combo, overrides)
      if (hit) {
        setConflict(
          fill(t("keys.conflict"), {
            key: formatCombo(combo, mac),
            action: t(hit.label),
          })
        )
        return
      }
      void keybindings.set(recordingId, combo)
      setRecordingId(null)
      setConflict(null)
    }
    window.addEventListener("keydown", onKeyDown, true)
    return () => window.removeEventListener("keydown", onKeyDown, true)
  }, [keybindings, mac, overrides, recordingId, t])

  return (
    <div data-shortcuts-section className="flex flex-col gap-2.5">
      <div className="flex items-center justify-between gap-2">
        <p className="text-[11px] text-muted-foreground">
          {t("keys.record_hint")}
        </p>
        <Button
          data-ui="control"
          data-reset-all-shortcuts
          size="xs"
          variant="outline"
          disabled={customCount === 0}
          className="shrink-0 gap-1"
          onClick={() => {
            void keybindings.resetAll()
            setRecordingId(null)
            setConflict(null)
          }}
        >
          <RotateCcwIcon className="size-3" />
          <span>{t("keys.reset_all")}</span>
        </Button>
      </div>
      {conflict ? (
        <p
          role="alert"
          data-shortcut-conflict
          className="rounded-[3px] border border-warn/40 bg-warn/10 px-2 py-1 text-[11px] text-warn"
        >
          {conflict}
        </p>
      ) : null}
      <div className="flex flex-col gap-3">
        {GROUPS.map((group) => {
          const items = BINDINGS.filter((item) => item.group === group.id)
          const fixed = FIXED_SHORTCUTS.filter(
            (item) => item.group === group.id
          )
          return (
            <section key={group.id} data-shortcut-group={group.id}>
              <h3 className="mb-1 border-b pb-1 text-[11px] font-medium text-muted-foreground">
                {t(group.label)}
              </h3>
              <div className="flex flex-col divide-y divide-border/40">
                {items.map((item) => {
                  const recording = recordingId === item.id
                  const custom = isCustomised(item.id, overrides)
                  const combos = activeCombos(item.id, overrides)
                  return (
                    <div
                      key={item.id}
                      data-shortcut={item.id}
                      className="flex min-h-[28px] items-center justify-between gap-2 py-1"
                    >
                      <span className="flex min-w-0 items-center gap-1.5 text-[11px]">
                        <span className="truncate">{t(item.label)}</span>
                        {custom ? (
                          <span
                            className="size-1.5 shrink-0 rounded-full bg-accent"
                            title={t("keys.customised")}
                          />
                        ) : null}
                      </span>
                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          data-ui="control"
                          data-record-shortcut={item.id}
                          aria-pressed={recording}
                          title={
                            recording
                              ? t("keys.recording_tip")
                              : t("keys.click_to_record")
                          }
                          onClick={() => {
                            setConflict(null)
                            setRecordingId((prev) =>
                              prev === item.id ? null : item.id
                            )
                          }}
                          className={cn(
                            "inline-flex h-[22px] min-w-[72px] items-center justify-center gap-1 rounded-[3px] border px-1.5 transition-colors outline-none",
                            recording
                              ? "border-accent bg-accent/15 text-accent"
                              : custom
                                ? "border-accent/50 bg-raised/80 hover:border-accent"
                                : "border-border/80 bg-raised/40 hover:border-accent/70 hover:bg-raised"
                          )}
                        >
                          {recording ? (
                            <span className="animate-pulse text-[10px] font-medium">
                              {t("keys.recording")}
                            </span>
                          ) : (
                            combos.map((combo, comboIndex) => (
                              <Fragment key={comboIndex}>
                                {comboIndex > 0 ? (
                                  <span className="text-[10px] text-dim">
                                    /
                                  </span>
                                ) : null}
                                <span className="flex items-center gap-0.5">
                                  {comboCaps(combo).map((cap) => (
                                    <Cap key={cap}>{keyCap(cap, mac)}</Cap>
                                  ))}
                                </span>
                              </Fragment>
                            ))
                          )}
                        </button>
                        <button
                          type="button"
                          data-ui="control"
                          data-reset-shortcut={item.id}
                          disabled={!custom}
                          aria-label={t("keys.reset_one")}
                          title={t("keys.reset_one")}
                          onClick={() => {
                            void keybindings.reset(item.id)
                            setConflict(null)
                            if (recordingId === item.id) {
                              setRecordingId(null)
                            }
                          }}
                          className={cn(
                            "inline-flex size-[22px] items-center justify-center rounded-[3px] text-muted-foreground transition-colors",
                            custom
                              ? "hover:bg-raised hover:text-foreground"
                              : "pointer-events-none opacity-0"
                          )}
                        >
                          <RotateCcwIcon className="size-3" />
                        </button>
                      </div>
                    </div>
                  )
                })}
                {fixed.map((item) => (
                  <div
                    key={item.label}
                    data-shortcut-fixed={item.label}
                    className="flex min-h-[28px] items-center justify-between gap-2 py-1 opacity-70"
                  >
                    <span className="truncate text-[11px]">
                      {t(item.label)}
                    </span>
                    <div className="flex shrink-0 items-center gap-1">
                      <span className="inline-flex h-[22px] items-center gap-1 px-1.5">
                        {item.keys.map((combo, comboIndex) => (
                          <Fragment key={comboIndex}>
                            {comboIndex > 0 ? (
                              <span className="text-[10px] text-dim">
                                {item.label === "keys.weight" ? "–" : "/"}
                              </span>
                            ) : null}
                            <span className="flex items-center gap-0.5">
                              {combo.map((cap) => (
                                <Cap key={cap}>{keyCap(cap, mac)}</Cap>
                              ))}
                            </span>
                          </Fragment>
                        ))}
                      </span>
                      <span className="w-[22px]" aria-hidden />
                    </div>
                  </div>
                ))}
              </div>
            </section>
          )
        })}
      </div>
    </div>
  )
}
