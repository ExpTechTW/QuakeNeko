import { expect, it } from "vitest"

import {
  documentTheme,
  hexRgba,
  parseThemeTokens,
  themeTokens,
  token,
  tokenCss,
  tokenRgba,
} from "./tokens.ts"

const SHEET = `
@theme inline {
    --color-panel: var(--panel);
}

:root,
.dark {
    /* a comment: --ignored: #000; */
    --panel: #0f1215;
    --accent: #e5a23a;
    --ring: var(--accent);
    --deep: var(--ring);
    --loop: var(--loop);
    --missing: var(--nowhere);
}

.light {
    --panel: #edeff1;
    --accent: #8a5806;
    --ring: var(--accent);
}
`

it("parses both themes and resolves aliases, leaving unknown and circular ones", () => {
  const tokens = parseThemeTokens(SHEET)
  expect(tokens.dark).toEqual({
    "--panel": "#0f1215",
    "--accent": "#e5a23a",
    "--ring": "#e5a23a",
    "--deep": "#e5a23a",
    "--loop": "var(--loop)",
    "--missing": "var(--nowhere)",
  })
  expect(tokens.light).toEqual({
    "--panel": "#edeff1",
    "--accent": "#8a5806",
    "--ring": "#8a5806",
  })
  // The @theme block's own custom properties are not a theme.
  expect(tokens.dark["--color-panel"]).toBeUndefined()
})

it("reads the page's stylesheet: each theme's tokens, aliases resolved", () => {
  expect(token("dark", "--card")).toBe(token("dark", "--panel"))
  expect(token("light", "--phase-s-pred")).toBe(token("light", "--phase-s"))
  expect(token("dark", "--accent")).not.toBe(token("light", "--accent"))
  expect(themeTokens("light")["--ok"]).toBe(token("light", "--live"))
  expect(() => token("dark", "--no-such-token")).toThrow()
})

it("turns a token into RGBA and canvas CSS", () => {
  expect(hexRgba("#ff8000")).toEqual([1, 128 / 255, 0, 1])
  expect(hexRgba("#fff")).toEqual([1, 1, 1, 1])
  expect(hexRgba("var(--x)")).toBeNull()
  const [r, g, b] = tokenRgba("dark", "--panel")
  expect([r, g, b].map((v) => Math.round(v * 255))).toEqual([15, 18, 21])
  expect(tokenCss("dark", "--panel")).toBe(token("dark", "--panel"))
  expect(tokenCss("dark", "--panel", 0.25)).toBe("rgba(15, 18, 21, 0.25)")
})

it("is dark without a document (the page puts the theme class on the root)", () => {
  expect(documentTheme()).toBe("dark")
})
