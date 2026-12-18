import type {
  DroppedPaths,
  EngineClient,
  ResponseEpochEntry,
  ResponseImportStats,
} from "@/engine/client.ts"

/**
 * How the user chose to use dropped response files: only until QuakeNeko
 * quits (`temporary`), or in the response library from now on (`saved`).
 */
export type ResponseUse = "temporary" | "saved"

/** What a drop on the review desk window needs. */
export interface WindowDrop {
  engine: Pick<EngineClient, "classifyDroppedPaths" | "importMseedPaths">
  /**
   * True when another part of the window owns the drop (Settings is open,
   * `settingsOpen`): this handler does nothing then. Read when the drop
   * comes, never later.
   */
  owned: boolean
  /** The waveform import's append rule, read when the drop comes. */
  append: boolean
  /** Asks how to use the response files (the workspace's `askResponses`). */
  askResponses: (paths: string[]) => void
  /** A waveform import that failed. */
  report: (error: unknown) => void
}

/**
 * A drop on the review desk window. While Settings is open it owns every
 * drop and nothing happens here. Otherwise the engine splits the paths by
 * what the files hold: the waveforms go to the waveform import at once,
 * with the same paths and append rule as before, and the response files are
 * asked about. A drop of both does both. When the split fails every path
 * goes to the waveform import, as before.
 */
export async function routeWindowDrop(
  paths: readonly string[],
  drop: WindowDrop
): Promise<void> {
  const clean = paths.filter((path) => path.trim().length > 0)
  if (drop.owned || clean.length === 0) {
    return
  }
  let split: DroppedPaths
  try {
    split = await drop.engine.classifyDroppedPaths(clean)
  } catch {
    split = { responses: [], others: clean }
  }
  if (split.others.length > 0) {
    drop.engine
      .importMseedPaths(split.others, drop.append)
      .catch((error: unknown) => drop.report(error))
  }
  if (split.responses.length > 0) {
    drop.askResponses(split.responses)
  }
}

/** What a drop on an analysis window needs. */
export interface AnalysisDrop {
  engine: Pick<EngineClient, "classifyDroppedPaths">
  /**
   * True when something else in the window owns the drop: its 儀器響應
   * dialog (whose panel saves what is dropped on it), or a response
   * question already open. Read when the drop comes.
   */
  owned: boolean
  /** Asks how to use the response files. */
  askResponses: (paths: string[]) => void
  /** Nothing dropped was a response file, or the files could not be split. */
  noResponses: () => void
}

/**
 * A drop on an analysis window. The window shows one channel and loads no
 * waveforms, so only the response files count: they are asked about, and
 * when there are none the window says so.
 */
export async function routeAnalysisDrop(
  paths: readonly string[],
  drop: AnalysisDrop
): Promise<void> {
  const clean = paths.filter((path) => path.trim().length > 0)
  if (drop.owned || clean.length === 0) {
    return
  }
  let responses: string[]
  try {
    responses = (await drop.engine.classifyDroppedPaths(clean)).responses
  } catch {
    responses = []
  }
  if (responses.length > 0) {
    drop.askResponses(responses)
  } else {
    drop.noResponses()
  }
}

/**
 * Imports dropped response files as `use` says: temporary epochs, or saved
 * ones exactly as Settings › Responses imports them. Returns that import's
 * counts (files scanned, epochs added and replaced, errors).
 */
export async function importDroppedResponses(
  engine: Pick<
    EngineClient,
    "importTemporaryResponseFiles" | "importResponseFiles"
  >,
  paths: string[],
  use: ResponseUse
): Promise<ResponseImportStats | null> {
  if (use === "temporary") {
    const summary = await engine.importTemporaryResponseFiles(paths)
    return summary.temporary_last_import
  }
  const summary = await engine.importResponseFiles(paths)
  return summary.last_import
}

/** The last part of a path, `/` or `\` separated. */
export function fileName(path: string): string {
  const parts = path.split(/[\\/]/).filter((part) => part.length > 0)
  return parts.at(-1) ?? path
}

/** The most file names the response dialog lists. */
export const LISTED_FILES = 3

/**
 * `{count}` and `{names}` of the response dialog: how many files, and the
 * first three file names joined by `separator`, with `…` when there are
 * more.
 */
export function droppedFilesLabel(
  paths: readonly string[],
  separator: string
): { count: string; names: string } {
  const names = paths.slice(0, LISTED_FILES).map(fileName).join(separator)
  return {
    count: String(paths.length),
    names: paths.length > LISTED_FILES ? `${names}${separator}…` : names,
  }
}

/** The actions of the temporary epochs in Settings › Responses. */
export interface TemporaryResponseActions {
  /** Moves one epoch into the response library. */
  save: (row: ResponseEpochEntry) => Promise<unknown>
  /** Removes one epoch; nothing saved is touched. */
  remove: (row: ResponseEpochEntry) => Promise<unknown>
  /** Moves every temporary epoch into the response library. */
  saveAll: () => Promise<unknown>
  /** Removes every temporary epoch. */
  removeAll: () => Promise<unknown>
}

/** The engine calls behind each temporary-epoch action. */
export function temporaryResponseActions(
  engine: Pick<
    EngineClient,
    | "saveTemporaryResponseEpoch"
    | "deleteTemporaryResponseEpoch"
    | "saveTemporaryResponses"
    | "clearTemporaryResponses"
  >
): TemporaryResponseActions {
  return {
    save: (row) =>
      engine.saveTemporaryResponseEpoch(
        row.net,
        row.sta,
        row.loc,
        row.cha,
        row.start_ms
      ),
    remove: (row) =>
      engine.deleteTemporaryResponseEpoch(
        row.net,
        row.sta,
        row.loc,
        row.cha,
        row.start_ms
      ),
    saveAll: () => engine.saveTemporaryResponses(),
    removeAll: () => engine.clearTemporaryResponses(),
  }
}
