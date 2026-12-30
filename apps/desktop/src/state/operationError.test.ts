import { afterEach, describe, expect, it, vi } from "vitest"

import {
  dismissOperationError,
  getOperationError,
  reportOperationFailure,
} from "./operationError.tsx"

vi.mock("@/engine/report.ts", () => ({
  reportToEngine: vi.fn(),
}))

describe("operation error banner state", () => {
  afterEach(() => {
    dismissOperationError()
  })

  it("records a reported failure so the banner can show", () => {
    reportOperationFailure("open_window", new Error("boom"))
    expect(getOperationError()).toMatchObject({ kind: "open_window" })
  })

  it("replaces a prior failure with the newest one", () => {
    reportOperationFailure("analysis", new Error("boom"))
    reportOperationFailure("helicorder", new Error("boom"))
    expect(getOperationError()).toMatchObject({ kind: "helicorder" })
  })

  it("dismiss clears the banner state", () => {
    reportOperationFailure("event_command", new Error("boom"))
    dismissOperationError()
    expect(getOperationError()).toBeNull()
  })
})
