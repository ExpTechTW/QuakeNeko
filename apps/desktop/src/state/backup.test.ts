import { describe, expect, it, vi } from "vitest"

import {
  MockEngine,
  type BackupCommand,
  type BackupReply,
  type BackupSectionInfo,
  type BackupSectionPreview,
  type BackupSummary,
  type EngineNotice,
} from "@/engine/client.ts"
import { LOCALES, localeKeys, translate, type Locale } from "@/i18n/index.ts"
import {
  backupActions,
  backupFailure,
  defaultExportTicks,
  defaultImportChoices,
  exportSections,
  formatBackupSummary,
  formatBytes,
  importPlan,
  PROBLEM_CODES,
} from "./backup.ts"

function info(
  section: BackupSectionInfo["section"],
  extra: Partial<BackupSectionInfo> = {}
): BackupSectionInfo {
  return {
    section,
    summary: { kind: "empty" },
    bytes: 10,
    items: null,
    default_export: true,
    read_only: false,
    ...extra,
  }
}

function row(
  section: string,
  extra: Partial<BackupSectionPreview> = {}
): BackupSectionPreview {
  return {
    section,
    known: true,
    summary: { kind: "empty" },
    bytes: 10,
    modes: ["overwrite", "skip"],
    default_mode: "overwrite",
    problems: [],
    diff: { fields: ["theme"] },
    importable: true,
    selected: true,
    ...extra,
  }
}

/** An engine whose backup replies come from `reply`, recording each command. */
function fakeEngine(reply: (cmd: BackupCommand) => BackupReply) {
  const sent: BackupCommand[] = []
  return {
    sent,
    engine: {
      backup: vi.fn((cmd: BackupCommand) => {
        sent.push(cmd)
        try {
          return Promise.resolve(reply(cmd))
        } catch (error) {
          return Promise.reject(error instanceof Error ? error : new Error(""))
        }
      }),
    },
  }
}

describe("the Backup tab's rules (docs/STATE.md P20)", () => {
  it("names a command's error by the code it starts with", () => {
    expect(PROBLEM_CODES).toHaveLength(14)
    expect(backupFailure(new Error('not_an_archive: format is "x"'))).toEqual({
      code: "not_an_archive",
      detail: 'format is "x"',
    })
    expect(backupFailure("too_large: over 256 MiB")).toEqual({
      code: "too_large",
      detail: "over 256 MiB",
    })
    // Another realm's error: not an `Error` here, but it has a message.
    expect(backupFailure({ message: "corrupt_gzip: crc mismatch" }).code).toBe(
      "corrupt_gzip"
    )
    expect(
      backupFailure(
        new Error(
          "the preview was discarded or has expired; preview the file again"
        )
      ).code
    ).toBe("expired")
    expect(backupFailure(new Error("disk: permission denied"))).toEqual({
      code: null,
      detail: "disk: permission denied",
    })
    expect(backupFailure(new Error("/tmp/x.gz: no such file"))).toEqual({
      code: null,
      detail: "/tmp/x.gz: no such file",
    })
  })

  it("ticks what `default_export` says, and never a section it cannot write", () => {
    const sections = [
      info("general"),
      info("map", { read_only: true }),
      info("window", { default_export: false }),
      info("responses", { default_export: false }),
      info("workspace"),
    ]
    const ticks = defaultExportTicks(sections)
    expect([...ticks]).toEqual(["general", "workspace"])
    ticks.add("responses")
    ticks.add("map")
    // Inventory order, read-only left out.
    expect(exportSections(sections, ticks)).toEqual([
      "general",
      "responses",
      "workspace",
    ])
  })

  it("plans only the ticked, importable sections, each with its mode", () => {
    const sections = [
      row("general"),
      row("sources", {
        modes: ["merge", "overwrite", "skip"],
        default_mode: "merge",
        diff: { added: 1, changed: 0, removed: 0, unchanged: 3 },
      }),
      row("map", { selected: false, diff: { fields: [] } }),
      row("monitor", {
        importable: false,
        selected: false,
        problems: [
          {
            code: "newer_schema",
            severity: "error",
            section: "monitor",
            message: "newer",
          },
        ],
      }),
      row("future", {
        known: false,
        modes: [],
        default_mode: "skip",
        importable: false,
        selected: false,
      }),
    ]
    const choices = defaultImportChoices(sections)
    expect(choices).toEqual({
      general: { selected: true, mode: "overwrite" },
      sources: { selected: true, mode: "merge" },
      map: { selected: false, mode: "overwrite" },
      monitor: { selected: false, mode: "overwrite" },
      future: { selected: false, mode: "skip" },
    })
    expect(importPlan(sections, choices)).toEqual({
      general: "overwrite",
      sources: "merge",
    })
    // Unticking leaves a section out; `skip` too; a disabled row stays out
    // whatever its choice; a mode the section does not allow is refused.
    expect(
      importPlan(sections, {
        ...choices,
        general: { selected: false, mode: "overwrite" },
        sources: { selected: true, mode: "skip" },
        map: { selected: true, mode: "overwrite" },
        monitor: { selected: true, mode: "overwrite" },
      })
    ).toEqual({ map: "overwrite" })
    expect(
      importPlan(sections, {
        ...choices,
        general: { selected: true, mode: "merge" },
      })
    ).toEqual({ sources: "merge" })
  })

  it("writes sizes for people", () => {
    expect(formatBytes(0)).toBe("0 B")
    expect(formatBytes(1023)).toBe("1023 B")
    expect(formatBytes(1536)).toBe("1.5 KB")
    expect(formatBytes(12 * 1024 * 1024)).toBe("12.0 MB")
  })
})

/** One summary of every kind, as the engine sends them. */
const EVERY_SUMMARY: BackupSummary[] = [
  { kind: "general", locale: "zh-TW", timezone: "taipei", theme: "dark" },
  { kind: "ntp_server", host: "time.example.org" },
  { kind: "ntp_built_in" },
  { kind: "sources", count: 2, names: ["EarthScope", "Private"] },
  { kind: "subscriptions", pinned: 1, unpinned: 2 },
  { kind: "stations", history_stations: 3, picker: "map" },
  { kind: "monitor", step_s: 30, window_s: 300, notify_magnitude: 3.5 },
  {
    kind: "locate",
    method: "phasenet",
    model: "taiwan_h14_1d",
    station_terms: true,
  },
  {
    kind: "display",
    density: "compact",
    pick_display: "all",
    palette: "inferno",
    spectro_window_s: 5,
  },
  { kind: "channel_prefs", channels: 4 },
  { kind: "map", base: "terrain" },
  { kind: "keybindings", overrides: 1 },
  { kind: "workspace", rows: 8 },
  { kind: "window", windows: 2 },
  { kind: "responses", epochs: 3, imported: 2, downloaded: 1, stations: 2 },
  { kind: "newer_schema", schema: 99 },
  { kind: "empty" },
]

/** Two English words in a row, the second lower-case: an untranslated sentence. */
const ENGLISH_WORDS = /\b[A-Za-z]{2,} [a-z]{2,}\b/
/** A letter of Chinese or Japanese. */
const CJK = /[\u3040-\u30ff\u3400-\u9fff]/

function summaryIn(locale: Locale, summary: BackupSummary): string {
  return formatBackupSummary(summary, (key) => translate(locale, key), locale)
}

describe("formatBackupSummary", () => {
  it("words every kind in English, with the noun following its count", () => {
    expect(EVERY_SUMMARY.map((s) => summaryIn("en", s))).toEqual([
      "繁體中文, UTC+8 (Taipei), Dark theme",
      "NTP server time.example.org",
      "Built-in NTP server",
      "2 sources: EarthScope, Private",
      "Channels: 1 pinned, 2 unpinned",
      "3 history stations, Map picker",
      "Every 30 s over 300 s, alert at M3.5",
      "phasenet, taiwan_h14_1d, station terms on",
      "Compact density, picks: All, Inferno palette, 5 s spectrogram window",
      "4 channels",
      "Terrain base map",
      "1 shortcut changed",
      "8 channel rows",
      "2 windows",
      "3 response epochs (2 imported, 1 downloaded), stations: 2",
      "Saved by a newer QuakeNeko (schema 99)",
      "—",
    ])
    // English has a singular form; one item takes it.
    expect(
      summaryIn("en", { kind: "sources", count: 1, names: ["Local"] })
    ).toBe("1 source: Local")
    expect(summaryIn("en", { kind: "channel_prefs", channels: 1 })).toBe(
      "1 channel"
    )
    expect(summaryIn("en", { kind: "window", windows: 0 })).toBe("0 windows")
    expect(
      summaryIn("en", {
        kind: "locate",
        method: "sta_lta",
        model: "taiwan_h14_1d",
        station_terms: false,
      })
    ).toBe("sta_lta, taiwan_h14_1d, station terms off")
  })

  it("words every kind in Taiwan Chinese, with the setting values' own labels", () => {
    expect(EVERY_SUMMARY.map((s) => summaryIn("zh-TW", s))).toEqual([
      "繁體中文、UTC+8（台北）、深色主題",
      "NTP 伺服器 time.example.org",
      "內建 NTP 伺服器",
      "2 個資料來源：EarthScope、Private",
      "手動訂閱 1 個頻道、取消訂閱 2 個頻道",
      "歷史資料 3 站，選站模式：地圖",
      "每 30 s 分析最近 300 s，規模 3.5 以上通知",
      "phasenet、taiwan_h14_1d、使用測站校正",
      "密度：緊湊、挑選顯示：全部、配色：Inferno（熔岩）、頻譜圖窗長 5 s",
      "4 個頻道",
      "底圖：地形",
      "已變更 1 個快捷鍵",
      "8 列頻道",
      "2 個視窗",
      "3 個響應時段（匯入 2、下載 1），共 2 個測站",
      "由較新版本的 QuakeNeko 儲存（結構版本 99）",
      "—",
    ])
  })

  it("leaves no key, placeholder or English sentence in any other locale", () => {
    // The check catches what the engine used to send.
    expect("0 pinned, 0 unpinned channels").toMatch(ENGLISH_WORDS)
    expect("every 30 s over 300 s, alert at M3").toMatch(ENGLISH_WORDS)
    expect("the built-in NTP server").toMatch(ENGLISH_WORDS)
    for (const locale of LOCALES) {
      const keys = new Set(localeKeys(locale))
      for (const summary of EVERY_SUMMARY) {
        const text = summaryIn(locale, summary)
        const what = `${locale} ${summary.kind}`
        expect(text, what).not.toMatch(
          /backup\.summary|\{[a-z_]+\}|lang\.|settings\.|history\.|wave\.|map\./
        )
        if (locale !== "en" && summary.kind !== "empty") {
          expect(text, what).toMatch(CJK)
          expect(text, what).not.toMatch(ENGLISH_WORDS)
          expect(text, what).not.toBe(summaryIn("en", summary))
        }
      }
      // Every kind's key, plural forms included, exists in every locale.
      for (const summary of EVERY_SUMMARY) {
        const plain = `backup.summary.${summary.kind}`
        const forms = [`${plain}_one`, `${plain}_other`]
        expect(
          keys.has(plain) || forms.every((k) => keys.has(k)),
          `${locale} ${summary.kind}`
        ).toBe(true)
      }
    }
  })

  it("shows a value this build has no label for as the engine spells it", () => {
    const future = {
      kind: "map",
      base: "satellite",
    } as unknown as BackupSummary
    expect(summaryIn("en", future)).toBe("satellite base map")
  })
})

describe("backupActions", () => {
  it("opens the dialogs with a null path; a closed dialog is null", async () => {
    const { engine, sent } = fakeEngine(() => ({ type: "cancelled" }))
    const actions = backupActions(engine)
    expect(await actions.export(["general"], false)).toBeNull()
    expect(await actions.preview()).toBeNull()
    expect(sent).toEqual([
      {
        type: "export",
        sections: ["general"],
        include_downloaded_responses: false,
        path: null,
      },
      { type: "preview", path: null },
    ])
  })

  it("Cancel discards the preview's token", async () => {
    const { engine, sent } = fakeEngine(() => ({ type: "discarded" }))
    await backupActions(engine).discard("t-1")
    expect(sent).toEqual([{ type: "discard", token: "t-1" }])
  })

  it("an apply that writes the workspace holds the layout until the reply", async () => {
    const events: string[] = []
    const hold = vi.fn(() => {
      events.push("hold")
      return (imported: boolean) => events.push(`release ${imported}`)
    })
    const applied: BackupReply = {
      type: "applied",
      sections: [
        {
          section: "workspace",
          mode: "overwrite",
          added: 0,
          changed: 1,
          removed: 0,
          unchanged: 0,
          problems: [],
        },
      ],
      restart_needed: false,
    }
    const { engine } = fakeEngine((cmd) => {
      events.push(cmd.type)
      if (cmd.type === "apply" && cmd.token === "stale") {
        throw new Error(
          "the preview was discarded or has expired; preview the file again"
        )
      }
      return applied
    })
    const actions = backupActions(engine, hold)
    await actions.apply("t", { workspace: "overwrite", general: "overwrite" })
    expect(events).toEqual(["hold", "apply", "release true"])

    // A failed apply wrote nothing: the waiting change is saved as usual.
    events.length = 0
    await expect(
      actions.apply("stale", { workspace: "overwrite" })
    ).rejects.toThrow("expired")
    expect(events).toEqual(["hold", "apply", "release false"])

    // Without the workspace in the plan, nothing is held.
    events.length = 0
    await actions.apply("t", { general: "overwrite", workspace: "skip" })
    expect(events).toEqual(["apply"])
    expect(hold).toHaveBeenCalledTimes(2)
  })

  it("over the MockEngine, an import of the workspace alone still echoes the view", async () => {
    const engine = new MockEngine()
    const notices: EngineNotice[] = []
    await engine.subscribeEvents((n) => notices.push(n))
    engine.seedArchive("mock://layout.json", {
      workspace: { schema: 1, data: { live_span_s: 900 } },
    })
    const actions = backupActions(engine, () => () => undefined)
    engine.backupOpenPath = "mock://layout.json"
    const preview = await actions.preview()
    expect(preview?.sections.map((s) => s.section)).toEqual(["workspace"])
    notices.length = 0
    await actions.apply(preview?.token ?? "", { workspace: "overwrite" })
    const configs = notices.filter((n) => n.type === "config")
    expect(configs).toHaveLength(1)
    const view = configs[0]?.type === "config" ? configs[0].config : null
    expect(view?.section_revisions.workspace).toBe(view?.revision)
    expect(view?.workspace).toBeUndefined()
  })
})
