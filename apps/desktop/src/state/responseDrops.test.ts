import { createElement } from "react"
import { renderToString } from "react-dom/server"
import { describe, expect, it, vi } from "vitest"

import {
  MockEngine,
  type ResponseEpochEntry,
  type ResponseInventorySummary,
} from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import { ResponseImportBody } from "@/shell/ResponseImportModal.tsx"
import { TemporaryResponsesSection } from "@/shell/ResponsesSettings.tsx"
import {
  droppedFilesLabel,
  fileName,
  importDroppedResponses,
  routeAnalysisDrop,
  routeWindowDrop,
  type AnalysisDrop,
  temporaryResponseActions,
  type TemporaryResponseActions,
  type WindowDrop,
} from "./responseDrops.ts"

/** A drop whose engine splits by name, as the mock does, and records calls. */
function spyDrop(overrides: Partial<WindowDrop> = {}) {
  const mock = new MockEngine()
  const engine = {
    classifyDroppedPaths: vi.fn((paths: string[]) =>
      mock.classifyDroppedPaths(paths)
    ),
    importMseedPaths: vi.fn((_paths: string[], _append?: boolean) =>
      Promise.resolve(1)
    ),
  }
  const askResponses = vi.fn<(paths: string[]) => void>()
  const report = vi.fn<(error: unknown) => void>()
  const drop: WindowDrop = {
    engine,
    owned: false,
    append: false,
    askResponses,
    report,
    ...overrides,
  }
  return { drop, engine, askResponses, report }
}

function epoch(
  sta: string,
  startMs: number,
  extra: Partial<ResponseEpochEntry> = {}
): ResponseEpochEntry {
  return {
    net: "TW",
    sta,
    loc: "",
    cha: "HHZ",
    start_ms: startMs,
    start: startMs / 1000,
    end: null,
    format: "stationxml",
    source_file: `/data/${sta}.xml`,
    stage_count: 1,
    sensitivity: 1e9,
    input_units: "M/S",
    temporary: true,
    ...extra,
  }
}

describe("a drop on the review desk window", () => {
  it("asks about response files and imports nothing", async () => {
    const { drop, engine, askResponses } = spyDrop()
    await routeWindowDrop(["/r/RESP.TW.NACB..HHZ", "/r/TW.xml"], drop)
    expect(engine.classifyDroppedPaths).toHaveBeenCalledWith([
      "/r/RESP.TW.NACB..HHZ",
      "/r/TW.xml",
    ])
    expect(askResponses).toHaveBeenCalledWith([
      "/r/RESP.TW.NACB..HHZ",
      "/r/TW.xml",
    ])
    expect(engine.importMseedPaths).not.toHaveBeenCalled()
  })

  it("imports waveforms as before, with the append rule read at the drop", async () => {
    const { drop, engine, askResponses } = spyDrop({ append: true })
    await routeWindowDrop(["/w/a.mseed", "/w/b.mseed"], drop)
    expect(engine.importMseedPaths).toHaveBeenCalledWith(
      ["/w/a.mseed", "/w/b.mseed"],
      true
    )
    expect(askResponses).not.toHaveBeenCalled()
  })

  it("does both for a drop of both", async () => {
    const { drop, engine, askResponses } = spyDrop()
    await routeWindowDrop(["/w/a.mseed", "/r/TW.xml", "/w/b.mseed"], drop)
    expect(engine.importMseedPaths).toHaveBeenCalledTimes(1)
    expect(engine.importMseedPaths).toHaveBeenCalledWith(
      ["/w/a.mseed", "/w/b.mseed"],
      false
    )
    expect(askResponses).toHaveBeenCalledWith(["/r/TW.xml"])
  })

  it("does nothing while Settings owns the drop", async () => {
    const { drop, engine, askResponses } = spyDrop({ owned: true })
    await routeWindowDrop(["/w/a.mseed", "/r/TW.xml"], drop)
    expect(engine.classifyDroppedPaths).not.toHaveBeenCalled()
    expect(engine.importMseedPaths).not.toHaveBeenCalled()
    expect(askResponses).not.toHaveBeenCalled()
  })

  it("ignores blank paths and an empty drop", async () => {
    const { drop, engine } = spyDrop()
    await routeWindowDrop(["", "  "], drop)
    expect(engine.classifyDroppedPaths).not.toHaveBeenCalled()
    await routeWindowDrop(["", "/w/a.mseed"], drop)
    expect(engine.classifyDroppedPaths).toHaveBeenCalledWith(["/w/a.mseed"])
  })

  it("sends every path to the waveform import when the split fails", async () => {
    const { drop, engine, askResponses } = spyDrop()
    engine.classifyDroppedPaths.mockRejectedValueOnce(new Error("io"))
    await routeWindowDrop(["/w/a.mseed", "/r/TW.xml"], drop)
    expect(engine.importMseedPaths).toHaveBeenCalledWith(
      ["/w/a.mseed", "/r/TW.xml"],
      false
    )
    expect(askResponses).not.toHaveBeenCalled()
  })

  it("reports a waveform import that fails", async () => {
    const { drop, engine, report } = spyDrop()
    const failure = new Error("bad file")
    engine.importMseedPaths.mockRejectedValueOnce(failure)
    await routeWindowDrop(["/w/a.mseed"], drop)
    await vi.waitFor(() => expect(report).toHaveBeenCalledWith(failure))
  })
})

describe("a drop on an analysis window", () => {
  function analysisDrop(overrides: Partial<AnalysisDrop> = {}) {
    const mock = new MockEngine()
    const engine = {
      classifyDroppedPaths: vi.fn((paths: string[]) =>
        mock.classifyDroppedPaths(paths)
      ),
    }
    const askResponses = vi.fn<(paths: string[]) => void>()
    const noResponses = vi.fn<() => void>()
    const drop: AnalysisDrop = {
      engine,
      owned: false,
      askResponses,
      noResponses,
      ...overrides,
    }
    return { drop, engine, askResponses, noResponses }
  }

  it("asks about the response files only", async () => {
    const { drop, askResponses, noResponses } = analysisDrop()
    await routeAnalysisDrop(["/d/TW.NACB.xml", "/d/wave.mseed"], drop)
    expect(askResponses).toHaveBeenCalledWith(["/d/TW.NACB.xml"])
    expect(noResponses).not.toHaveBeenCalled()
  })

  it("says so when nothing dropped is a response file", async () => {
    const { drop, askResponses, noResponses } = analysisDrop()
    await routeAnalysisDrop(["/d/wave.mseed"], drop)
    expect(askResponses).not.toHaveBeenCalled()
    expect(noResponses).toHaveBeenCalledOnce()
  })

  it("says so when the files cannot be split", async () => {
    const { drop, askResponses, noResponses } = analysisDrop({
      engine: {
        classifyDroppedPaths: () => Promise.reject(new Error("io")),
      },
    })
    await routeAnalysisDrop(["/d/TW.NACB.xml"], drop)
    expect(askResponses).not.toHaveBeenCalled()
    expect(noResponses).toHaveBeenCalledOnce()
  })

  it("does nothing while the 儀器響應 dialog or a question owns the drop", async () => {
    const { drop, engine, askResponses, noResponses } = analysisDrop({
      owned: true,
    })
    await routeAnalysisDrop(["/d/TW.NACB.xml"], drop)
    expect(engine.classifyDroppedPaths).not.toHaveBeenCalled()
    expect(askResponses).not.toHaveBeenCalled()
    expect(noResponses).not.toHaveBeenCalled()
  })

  it("ignores blank paths and an empty drop", async () => {
    const { drop, engine, noResponses } = analysisDrop()
    await routeAnalysisDrop(["  ", ""], drop)
    expect(engine.classifyDroppedPaths).not.toHaveBeenCalled()
    expect(noResponses).not.toHaveBeenCalled()
  })
})

describe("the response dialog's first step", () => {
  const zh = (key: string) => translate("zh-TW", key)

  it("offers both uses with 暫時使用 selected, then 下一步, and no 取消", () => {
    const html = renderToString(
      createElement(ResponseImportBody, {
        paths: ["/d/TW.NACB.xml"],
        engine: new MockEngine(),
        t: zh,
        onClose: () => {},
        nextRef: { current: null },
      })
    )
    expect(html).toContain('role="radiogroup"')
    expect(html.match(/role="radio"/g)?.length).toBe(2)
    expect(html).toMatch(
      /aria-checked="true"[^>]*data-response-use="temporary"/
    )
    expect(html).toMatch(/aria-checked="false"[^>]*data-response-use="saved"/)
    expect(html).toContain("data-response-import-next")
    expect(html).toContain("下一步")
    expect(html).not.toContain("取消")
    expect(html).toContain("1 個響應檔：TW.NACB.xml")
  })
})

describe("the response dialog's choice", () => {
  it("暫時使用 imports temporary epochs and returns their counts", async () => {
    const engine = new MockEngine()
    const temporary = vi.spyOn(engine, "importTemporaryResponseFiles")
    const saved = vi.spyOn(engine, "importResponseFiles")
    const stats = await importDroppedResponses(
      engine,
      ["/r/a.xml", "/r/b.xml"],
      "temporary"
    )
    expect(temporary).toHaveBeenCalledWith(["/r/a.xml", "/r/b.xml"])
    expect(saved).not.toHaveBeenCalled()
    expect(stats).toEqual({
      files_scanned: 2,
      added: 0,
      replaced: 0,
      errors: [],
    })
    expect((await engine.getResponsesSummary()).last_import).toBeNull()
  })

  it("保存到響應庫 imports as Settings › Responses does", async () => {
    const engine = new MockEngine()
    const temporary = vi.spyOn(engine, "importTemporaryResponseFiles")
    const saved = vi.spyOn(engine, "importResponseFiles")
    const stats = await importDroppedResponses(engine, ["/r/a.xml"], "saved")
    expect(saved).toHaveBeenCalledWith(["/r/a.xml"])
    expect(temporary).not.toHaveBeenCalled()
    expect(stats?.files_scanned).toBe(1)
    expect(
      (await engine.getResponsesSummary()).temporary_last_import
    ).toBeNull()
  })

  it("names the first three files", () => {
    expect(fileName("/a/b/RESP.TW.NACB..HHZ")).toBe("RESP.TW.NACB..HHZ")
    expect(fileName("C:\\resp\\TW.xml")).toBe("TW.xml")
    expect(droppedFilesLabel(["/a/x.xml", "/b/y.xml"], "、")).toEqual({
      count: "2",
      names: "x.xml、y.xml",
    })
    expect(
      droppedFilesLabel(["/1.xml", "/2.xml", "/3.xml", "/4.xml"], ", ")
    ).toEqual({ count: "4", names: "1.xml, 2.xml, 3.xml, …" })
  })
})

describe("the temporary epochs in Settings › Responses", () => {
  function engineSpies() {
    const summary = {} as ResponseInventorySummary
    return {
      saveTemporaryResponseEpoch: vi.fn(() => Promise.resolve(summary)),
      deleteTemporaryResponseEpoch: vi.fn(() => Promise.resolve(summary)),
      saveTemporaryResponses: vi.fn(() => Promise.resolve(summary)),
      clearTemporaryResponses: vi.fn(() => Promise.resolve(summary)),
    }
  }

  it("each action calls its engine method", async () => {
    const engine = engineSpies()
    const actions = temporaryResponseActions(engine)
    const row = epoch("NACB", 1_600_000_000_000, { loc: "00" })
    await actions.save(row)
    expect(engine.saveTemporaryResponseEpoch).toHaveBeenCalledWith(
      "TW",
      "NACB",
      "00",
      "HHZ",
      1_600_000_000_000
    )
    await actions.remove(row)
    expect(engine.deleteTemporaryResponseEpoch).toHaveBeenCalledWith(
      "TW",
      "NACB",
      "00",
      "HHZ",
      1_600_000_000_000
    )
    await actions.saveAll()
    expect(engine.saveTemporaryResponses).toHaveBeenCalledTimes(1)
    await actions.removeAll()
    expect(engine.clearTemporaryResponses).toHaveBeenCalledTimes(1)
  })

  it("the mock's actions move or drop temporary epochs only", async () => {
    const engine = new MockEngine()
    engine.addTemporaryResponseEpochs([
      epoch("NACB", 1_000),
      epoch("SSLB", 2_000),
      epoch("TPUB", 3_000),
    ])
    const actions = temporaryResponseActions(engine)
    let summary = await engine.getResponsesSummary()
    expect(summary.temporary_epoch_count).toBe(3)
    expect(summary.epoch_count).toBe(0)

    await actions.save(epoch("NACB", 1_000))
    summary = await engine.getResponsesSummary()
    expect([summary.epoch_count, summary.temporary_epoch_count]).toEqual([1, 2])
    expect((await engine.queryResponses())[0]?.temporary).toBe(false)

    await actions.remove(epoch("SSLB", 2_000))
    summary = await engine.getResponsesSummary()
    expect([summary.epoch_count, summary.temporary_epoch_count]).toEqual([1, 1])

    await actions.saveAll()
    summary = await engine.getResponsesSummary()
    expect([summary.epoch_count, summary.temporary_epoch_count]).toEqual([2, 0])

    engine.addTemporaryResponseEpochs([epoch("YULB", 4_000)])
    await actions.removeAll()
    summary = await engine.getResponsesSummary()
    expect([summary.epoch_count, summary.temporary_epoch_count]).toEqual([2, 0])
  })

  const zh = (key: string) => translate("zh-TW", key)
  const idle: TemporaryResponseActions = {
    save: () => Promise.resolve(),
    remove: () => Promise.resolve(),
    saveAll: () => Promise.resolve(),
    removeAll: () => Promise.resolve(),
  }

  it("is hidden when nothing is in use for now", () => {
    const html = renderToString(
      createElement(TemporaryResponsesSection, {
        rows: [],
        busy: false,
        t: zh,
        run: () => {},
        actions: idle,
      })
    )
    expect(html).toBe("")
  })

  it("lists each temporary epoch with its badge, 保存 and 移除", () => {
    const html = renderToString(
      createElement(TemporaryResponsesSection, {
        rows: [epoch("NACB", 1_000), epoch("SSLB", 2_000, { loc: "00" })],
        busy: false,
        t: zh,
        run: () => {},
        actions: idle,
      })
    )
    expect(html).toContain("data-temporary-responses")
    expect(html).toContain("暫時使用中（關閉 QuakeNeko 後移除）")
    expect(html).toContain("全部保存")
    expect(html).toContain("全部移除")
    expect(html).toContain('data-temporary-response-row="TW.NACB.--.HHZ"')
    expect(html).toContain('data-temporary-response-row="TW.SSLB.00.HHZ"')
    expect(html.match(/data-temporary-save="/g)?.length).toBe(2)
    expect(html.match(/data-temporary-remove="/g)?.length).toBe(2)
    expect(html.match(/>暫時</g)?.length).toBe(2)
  })

  it("its buttons run the matching actions", () => {
    const row = epoch("NACB", 1_000)
    const calls: string[] = []
    const actions: TemporaryResponseActions = {
      save: (r) => Promise.resolve(calls.push(`save ${r.sta}`)),
      remove: (r) => Promise.resolve(calls.push(`remove ${r.sta}`)),
      saveAll: () => Promise.resolve(calls.push("saveAll")),
      removeAll: () => Promise.resolve(calls.push("removeAll")),
    }
    const tree = TemporaryResponsesSection({
      rows: [row],
      busy: false,
      t: zh,
      run: (change) => void change(),
      actions,
    })
    for (const attr of [
      "data-temporary-save-all",
      "data-temporary-remove-all",
      "data-temporary-save",
      "data-temporary-remove",
    ]) {
      const onClick = findByProp(tree, attr)?.props.onClick
      expect(typeof onClick, attr).toBe("function")
      ;(onClick as () => void)()
    }
    expect(calls).toEqual(["saveAll", "removeAll", "save NACB", "remove NACB"])
  })
})

interface Element {
  props: Record<string, unknown>
}

/** The first React element in `node` with prop `name`, depth first. */
function findByProp(node: unknown, name: string): Element | null {
  if (Array.isArray(node)) {
    for (const child of node) {
      const found = findByProp(child, name)
      if (found) return found
    }
    return null
  }
  if (node === null || typeof node !== "object" || !("props" in node)) {
    return null
  }
  const element = node as Element
  if (name in element.props) {
    return element
  }
  return findByProp(element.props.children, name)
}
