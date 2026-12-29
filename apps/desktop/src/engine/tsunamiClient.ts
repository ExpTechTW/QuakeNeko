import type {
  TsunamiCatalog,
  TsunamiField,
  TsunamiOutcome,
  TsunamiPrefill,
  TsunamiRequest,
  TsunamiResolution,
} from "./tsunami.ts"

/** The commands of the tsunami window: `EngineClient.tsunami`. */
export interface TsunamiClient {
  /**
   * Opens the window, or a new tab in it, filled from an event when `prefill`
   * names one. Rejects when that event has no location.
   */
  open(prefill?: TsunamiPrefill): Promise<void>
  catalog(): Promise<TsunamiCatalog>
  /** What the blank values of `request` will be, and what the run will cost. */
  resolve(request: TsunamiRequest): Promise<TsunamiResolution>
  start(request: TsunamiRequest): Promise<{ id: number }>
  /** What the run was started with; null when it was closed. */
  request(id: number): Promise<TsunamiRequest | null>
  cancel(id: number): Promise<void>
  /** Cancels the run and drops its result. */
  close(id: number): Promise<void>
  /** Rejects unless the run is done. */
  outcome(id: number): Promise<TsunamiOutcome>
  /**
   * A field as bytes (`decodeField`). Without `frame` the newest moment, the
   * only one there is during a run.
   */
  field(
    id: number,
    field: TsunamiField,
    grid: number,
    frame?: number
  ): Promise<ArrayBuffer>
  /** The share picture, a PNG in base64. */
  renderPng(
    id: number,
    theme: "dark" | "light",
    tzOffsetSecs: number
  ): Promise<string>
  /** The path written, or null when cancelled. */
  savePng(
    id: number,
    theme: "dark" | "light",
    tzOffsetSecs: number,
    defaultName?: string
  ): Promise<string | null>
}

/** A base64 text as bytes: how the bridge sends a field. */
export function base64Bytes(text: string): ArrayBuffer {
  const raw = atob(text)
  const bytes = new Uint8Array(raw.length)
  for (let i = 0; i < raw.length; i += 1) {
    bytes[i] = raw.charCodeAt(i)
  }
  return bytes.buffer
}

/** The commands over `call`, which sends one by name with its arguments. */
export function tsunamiClient(
  call: (command: string, args?: Record<string, unknown>) => Promise<unknown>
): TsunamiClient {
  return {
    open: async (prefill) => {
      await call("open_tsunami_window", { prefill: prefill ?? null })
    },
    catalog: () => call("tsunami_catalog") as Promise<TsunamiCatalog>,
    resolve: (request) =>
      call("tsunami_resolve", { request }) as Promise<TsunamiResolution>,
    start: (request) =>
      call("tsunami_start", { request }) as Promise<{ id: number }>,
    request: (id) =>
      call("tsunami_request", { id }) as Promise<TsunamiRequest | null>,
    cancel: async (id) => {
      await call("tsunami_cancel", { id })
    },
    close: async (id) => {
      await call("tsunami_close", { id })
    },
    outcome: (id) => call("tsunami_outcome", { id }) as Promise<TsunamiOutcome>,
    field: async (id, field, grid, frame) => {
      const answer = await call("tsunami_field", { id, field, grid, frame })
      return typeof answer === "string"
        ? base64Bytes(answer)
        : (answer as ArrayBuffer)
    },
    renderPng: (id, theme, tzOffsetSecs) =>
      call("render_tsunami_png", {
        id,
        theme,
        tzOffsetSecs,
      }) as Promise<string>,
    savePng: (id, theme, tzOffsetSecs, defaultName) =>
      call("save_tsunami_png", {
        id,
        theme,
        tzOffsetSecs,
        defaultName,
      }) as Promise<string | null>,
  }
}
