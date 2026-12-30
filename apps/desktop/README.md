# QuakeNeko desktop

The desktop application: a Tauri 2 shell in `src-tauri/` and its React page in `src/`. The page only
displays: it sends intents and draws what Rust returns. Data, time and signal processing live in
[`crates/qn-engine`](../../crates/qn-engine).

| Document | What it covers |
|---|---|
| [docs/ARCHITECTURE.md](../../docs/ARCHITECTURE.md) | how engine, shell and page work together |
| [docs/DESIGN.md](../../docs/DESIGN.md) | how the interface looks and behaves |
| [docs/CHARTS.md](../../docs/CHARTS.md) | the rules every chart follows |
| [docs/DEVELOPMENT.md](../../docs/DEVELOPMENT.md) | setting up, checks, self-check modes, every environment variable |

## Run

```bash
bun install
bun run tauri dev
```

This builds the Rust side and opens the program, with the page served by Vite on port 1420. Changes to
the page appear at once; changes to Rust rebuild and restart the program.

## Folders

| Path | Holds |
|---|---|
| `src/main.tsx`, `src/App.tsx` | the entry, which picks the page by the kind of window; the live window and the review desk |
| `src/shell/` | window frame, top bar, settings, dialogs, the smaller windows |
| `src/panes/`, `src/components/` | the panels; shared parts, with the basic controls in `components/ui/` |
| `src/wave/` | waveform, spectra, spectrogram and particle-motion plots (WebGL2), the helicorder |
| `src/map/` | the map |
| `src/event/` | picks, location and magnitudes of the current event |
| `src/monitor/` | the alerts of the auto monitor |
| `src/tsunami/` | the tsunami window: form, map, result |
| `src/engine/` | the client of the Tauri commands, the decoder of binary frames, and two stand-ins for the shell: `MockEngine` and `BridgeEngine` |
| `src/state/` | page state, the mirror of the settings, key bindings |
| `src/i18n/` | the UI strings |
| `src/lib/` | shared helpers: design tokens, density, intensity and tsunami colours; the tests that guard the style rules |
| `src-tauri/src/lib.rs` | start-up |
| `src-tauri/src/hub.rs`, `shell.rs` | one engine for each live or review window; what a window may ask of it |
| `src-tauri/src/commands/` | the Tauri commands, by subject |
| `src-tauri/src/notice.rs` | what Rust sends to the page |
| `src-tauri/src/memory.rs`, `process_memory.rs` | what the app's memory goes to |
| `src-tauri/src/checks/`, `modes.rs` | the [self-check modes](../../docs/DEVELOPMENT.md#self-check-modes) |
| `src-tauri/src/bridge.rs` | the shell over a WebSocket, for browser tests (feature `bridge`) |
| `e2e/` | Playwright tests, with recorded frames in `e2e/fixtures/` |

## Check and test

```bash
bun run lint         # oxlint
bun run typecheck    # tsc
bun run test         # unit tests (vitest), next to the code as *.test.ts
bun run build        # the page, into dist/
bun run format       # prettier, rewrites files
QN_BROWSER=webkit bunx playwright test    # the page in a browser
```

`tool/check/ci.sh --frontend` runs the first four as CI does. CI does not run the Playwright suite
on pull requests: run it yourself after a change to the interface. On `main` pushes only, CI runs
two warning-level pilots — `smoke-windows` (the `QN_SMOKE` check against the Windows x86_64
binary) and `e2e-smoke` (`QN_E2E_SMOKE=1`, the offline recorded-frame subset). See
[Desktop validation pilots](../../docs/DEVELOPMENT.md#desktop-validation-pilots-phase-b).

### Playwright and the harness

`harness.html` shows the page in an ordinary browser, without the shell: `MockEngine` answers in place of
Rust and draws recorded frames. Playwright starts its own Vite server on port 4173 and opens that page.
WebKit is the engine the program uses on macOS and Linux, and its runs are faster than those of the default,
Chromium. A browser has to be installed once: `bunx playwright install webkit`.

To look at the harness yourself, run `bun run dev` and open `http://localhost:1420/harness.html`. The server
of a running `bun run tauri dev` shows it too. The URL takes these parameters:

| Parameter | Effect |
|---|---|
| `theme=light` | light theme; dark otherwise |
| `locale=en` | language: `zh-TW` (the default), `zh-CN`, `en`, `ja`, `ko` |
| `mode=manual` | the review desk instead of the live window |
| `mode=helicorder` | the helicorder of the channel `nslc=<NET.STA.LOC.CHA>`; `source=manual` opens it as from a review desk |
| `mode=analysis` | the intensity analysis of the channel `nslc=…`. `MockEngine` has none, so the page shows its error unless a test supplies one |
| `mode=tsunami` | the tsunami window over a made-up sea; `event` fills its first tab from an event |
| `frame=3h` | the recorded 3-hour frame instead of the 120-second one |
| `rows=0` | no waveform rows |
| `span=<seconds>`, `fixed` | the length of the time window; a fixed window instead of a live one |
| `engine=opener` | shares the engine of the page that opened this one, for tests of two windows |
| `bridge=ws://127.0.0.1:<port>` | a real engine instead of the mock, see [the bridge](../../docs/DEVELOPMENT.md#the-bridge) |

`e2e/fixtures/*.bin` are frames of the real engine. [e2e/fixtures/README.md](e2e/fixtures/README.md) says what
each one holds and how to record it again.

## Add a UI string

1. Add the same key to all five files in `src/i18n/locales/`: `zh-TW.json`, `zh-CN.json`, `en.json`,
   `ja.json`, `ko.json`.
2. Show it with `t("the.key")`. For a text with placeholders such as `{name}`, use
   `fill(t("the.key"), { name })`.
3. Run `bun run test`.

The tests do not check the wording. Use one Traditional Chinese term for one thing: 頻道 for a channel (not
通道), 分量 for a component, 列 for a waveform row; 時間窗 for a span of time, 窗長 only for the spectrogram's
window, 視窗 only for a window of the program; 挑選 for a pick, counted in 筆; 震相 for a phase; 點一下 and
點兩下 for clicks. A number and its unit have a space between them (`5 s`). A disabled control says what to do
first (請先…). `zh-CN.json` uses the terms of mainland China (台站, 通道, 震级), not converted characters.

Two tests watch over the strings. `parity.test.ts` fails when the five files differ in keys, when the code
names a key that does not exist, and when no code uses a key. A key put together at run time has to be listed
in its `DYNAMIC_KEYS`. `literals.test.ts` fails on text written into a component instead of a locale file;
names that are the same in every language are listed in its `ALLOWED_WORDS` and `ALLOWED_CJK`.
