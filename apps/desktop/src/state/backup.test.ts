import { describe, expect, it, vi } from "vitest"

import {
  MockEngine,
  type BackupCommand,
  type BackupReply,
  type BackupSectionInfo,
  type BackupSectionPreview,
  type EngineNotice,
} from "@/engine/client.ts"
import {
  backupActions,
  backupFailure,
  defaultExportTicks,
  defaultImportChoices,
  exportSections,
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
    summary: section,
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
    summary: section,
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
    expect(
      backupFailure(new Error('not_an_archive: format is "x"'))
    ).toEqual({ code: "not_an_archive", detail: 'format is "x"' })
    expect(backupFailure("too_large: over 256 MiB")).toEqual({
      code: "too_large",
      detail: "over 256 MiB",
    })
    // Another realm's error: not an `Error` here, but it has a message.
    expect(
      backupFailure({ message: "corrupt_gzip: crc mismatch" }).code
    ).toBe("corrupt_gzip")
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
