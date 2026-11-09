import { expect, it } from "vitest"

import { engineInfoLabel } from "./engine-info.ts"

it("formats the engine version returned by the shell", () => {
  expect(engineInfoLabel("0.1.0")).toBe("qn-engine 0.1.0")
})
