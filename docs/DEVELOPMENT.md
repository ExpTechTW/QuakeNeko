# Development

How to set up, build, test and debug QuakeNeko, for contributors. What each crate does is in the table of
[CLAUDE.md](../CLAUDE.md#crates-crates); how the parts work together is in [ARCHITECTURE.md](ARCHITECTURE.md);
the page has its own guide in [apps/desktop/README.md](../apps/desktop/README.md).

## Set up

`mise.toml` names the versions of Rust and Bun, and CI installs the same ones. Install
[mise](https://mise.jdx.dev/) and run `mise install` in the repository. There is no `rust-toolchain` file, so
run `cargo` where mise is active or as `mise exec -- cargo …`; an old `RUSTUP_TOOLCHAIN` in the shell would
choose another compiler. `rust-version` in `Cargo.toml` is the oldest compiler the code claims to support, not
the one to use.

Building needs the C toolchain of the system: Xcode Command Line Tools on macOS, the MSVC build tools on
Windows. On Debian and Ubuntu:

```bash
sudo apt-get install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev \
  libgtk-3-dev libssl-dev libasound2-dev clang lld
```

Then start the program:

```bash
cd apps/desktop
bun install
bun run tauri dev
```

Debug builds compile the numerical and engine crates with optimisation (`[profile.dev.package.*]` in
`Cargo.toml`). Without it `tauri dev` stalls on live data; the comment there has the measurements.

## Checks and git hooks

`tool/check/ci.sh` runs what CI runs, with the versions of `mise.toml`:

| Option | Runs |
|---|---|
| none | everything below |
| `--fast` | everything except the Rust tests |
| `--frontend` | lint, type check, unit tests and build of the page |
| `--rust` | the three below |
| `--rust-fmt` | `cargo fmt --all -- --check` |
| `--rust-clippy` | `cargo clippy --workspace --all-targets -- -D warnings` |
| `--rust-test` | `cargo test --workspace` |

`tool/check/commits.sh` checks commit messages against [commit.md](../commit.md): HEAD by default, or a range,
`--all`, or `--message <file>`.

Switch the hooks on once per clone with `git config core.hooksPath .githooks`. `commit-msg` checks the message.
`pre-push` checks the messages of the commits being pushed and then runs `ci.sh`; `QN_PREPUSH_FAST=1 git push`
makes that `ci.sh --fast`.

On GitHub, `ci.yml` checks the commit messages, that a pull request is rebased on its base without merge
commits, and the workflow files. It then runs the parts of `ci.sh` on Ubuntu, and compiles the program for
macOS, Windows and Linux on both architectures. A push to `main` that publishes a snapshot is compiled by
`release.yml` instead. Both compile the two macOS architectures one after the other on one machine, because
GitHub has few of them. `retry.yml` runs jobs again that never got a machine, up to six attempts.

## Tests

`cargo test --workspace` works offline and needs nothing outside the repository. A test that cannot meet this
is marked `#[ignore]`.

| Where | What |
|---|---|
| `crates/*/src` | unit tests beside the code |
| `crates/*/tests` | integration tests, one file per subject |
| `crates/*/tests/fixtures` | small recorded or computed data; the `README.md` there says how each file was made |
| `apps/desktop/src/**/*.test.ts` | unit tests of the page (vitest) |
| `apps/desktop/e2e` | the page in a browser, with a mock engine (Playwright); not run by CI |

The Rust tests compare with one of three things: a result known exactly (an analytic solution, a round trip),
a reference program (gdms-eq, HypoGo, ObsPy, SciPy) whose output is stored as a fixture, or the code's own earlier
result: a stored file, a hash in the test, or a copy of the earlier code. Files named `*_bitwise.rs` and
`*_bits.rs` are of the last kind. They pin results to the last bit, so that a change meant only to make the code
faster is seen to change nothing. When a result is meant to change, replace the hash, or write the file again with
the variable in [Rewrite stored results](#rewrite-stored-results), and look at the difference before you commit it.

Many of these run only on macOS with Apple Silicon, because other systems' maths libraries differ in the
last bits. CI tests on Ubuntu and does not run them, so run them on such a Mac when you change numerical code.
`git grep 'target_arch = "aarch64"'` finds them.

### Ignored tests

`git grep '#\[ignore'` lists them, each with its reason:

| Reason | Where |
|---|---|
| needs the network: EarthScope, USGS, IRIS Syngine, GEBCO, an NTP server | `qn-net` (`fdsn_http`, `gebco`, `seedlink`, `seedlink_v4`, `sntp`), `qn-engine` (`engine`, `mwp_parity`, `wphase_parity`, `teleseismic_hokkaido`, `md2_noise_diag`, one of `kumamoto_mw_diag`, `src/live_replay.rs`), `qn-pipeline` (`depth_phase_real`) |
| needs data that is not in the repository | `qn-engine` (`jma_magnitudes`, `kumamoto_mw_diag`, `src/regional_check.rs`), `qn-pipeline` (`src/qc.rs`, one of `e2e_gdms`), `qn-magnitude` (`src/cmt.rs`, `src/gf_compact.rs`), `qn-velocity` (`terms`) |
| takes minutes: full 3-D travel-time tables | `qn-pipeline` (one of `e2e_gdms`), `qn-velocity` (`tt3d`) |
| measures time and checks nothing | `qn-core`, `qn-engine` (`src/viewport.rs`), `qn-magnitude`, `qn-mseed`, `qn-net`, `qn-picker`, `qn-velocity` |
| writes files to compare with ObsPy by hand | `qn-mseed` (`writer`) |

Run one by name, in release mode when it computes much:

```bash
cargo test -p qn-engine --release --test wphase_parity -- --ignored --nocapture wphase_against_gcmt
```

The comment at the top of each file gives its exact command and the variables it reads.

## Self-check modes

The program itself can run a check and exit; status 0 means it passed. A check uses settings held in memory and
temporary log and event folders, and leaves out the tray and the updater, so your own settings and events are
not touched. If several of the variables are set, the first in this table counts.

| Variable | Check | Network |
|---|---|---|
| `QN_SMOKE=1` | the page draws the recorded frame `crates/qn-engine/tests/fixtures/frame_v1.bin` within 30 s | none |
| `QN_RECORD=1` | records the missing frames of `apps/desktop/e2e/fixtures/` from a real session, within 6 minutes | EarthScope |
| `QN_EVENTCHECK=1` | fetches the earthquake of 2026-11-08 13:50 UTC, then picks, locates and measures it, within 5 minutes | EarthScope |
| `QN_REALCHECK=<seconds>` | runs a live session that long and prints what each row received; passes when at least 5 rows hold data | EarthScope |

Build the program with its page first. A plain `cargo build` gives a program that expects the page from the
development server on port 1420.

```bash
cd apps/desktop
bun run tauri build --debug --no-bundle
QN_SMOKE=1 ../../target/debug/quakeneko-desktop
```

## Desktop validation pilots (Phase B)

Two CI jobs in `.github/workflows/ci.yml` pilot the desktop validation that
would otherwise only be exercised by hand. Both run on `main` pushes only,
are `continue-on-error` pilots, and report a failure as a workflow warning
instead of failing CI. Neither gates a release, and neither is evidence of
full runtime coverage: a clean pilot record is what would justify promoting
either one.

| Job | What it runs | Local equivalent |
|---|---|---|
| `smoke-windows` | builds the Windows x86_64 desktop binary (`tauri build --no-bundle`) and runs it with `QN_SMOKE=1` | `cd apps/desktop && bun run tauri build --no-bundle --target x86_64-pc-windows-msvc`, then `QN_SMOKE=1 ../../target/x86_64-pc-windows-msvc/release/quakeneko-desktop.exe` |
| `e2e-smoke` | Playwright against the recorded-frame suite only (`e2e/real-frames.spec.ts`, fixtures in `e2e/fixtures/`) | `cd apps/desktop && QN_E2E_SMOKE=1 bunx playwright test` |

`QN_E2E_SMOKE=1` confines Playwright to that one offline recorded-frame
file; without it the full `e2e/` suite runs as before. The resource-dir
side of this phase is covered by unit tests in
`crates/qn-engine/src/assets.rs` (resource-dir resolution for the GF store
and report fonts, and the `tauri.conf.json` package inventory).

## The bridge

With the cargo feature `bridge` the shell can run without a window and serve one WebSocket client on
`127.0.0.1`. The page then runs in an ordinary browser on the real engine, which is how to debug the two together
or to run the Playwright tests in `apps/desktop/e2e/real/`.

```bash
QN_BRIDGE=9001 cargo run -p quakeneko-desktop --features bridge

# in apps/desktop, in another terminal
bun run dev        # then open http://localhost:1420/harness.html?bridge=ws://127.0.0.1:9001
QN_REAL=ws://127.0.0.1:9001 bunx playwright test e2e/real
```

It connects to the real data sources. Settings are held in memory, and events are saved in a temporary folder
unless `QN_EVENTS_DIR` is set.

## Environment variables

Nothing here is needed to use the program. "Set" means that any value counts. Paths under `src-tauri/`, `e2e/` and
`scripts/` are in `apps/desktop/`, those under `qn-…/` in `crates/`.

### Read by the program

| Name | What it does | Read by |
|---|---|---|
| `QN_LOG_DIR` | folder for the logs | `src-tauri/src/paths.rs`, `lib.rs` |
| `QN_EVENTS_DIR` | folder for saved and automatic events | `src-tauri/src/paths.rs`, `bridge.rs` |
| `QN_GF_STORE` | file to use instead of the bundled Green's functions for Mw\* | `qn-engine/src/assets.rs` |
| `QN_SMOKE`, `QN_RECORD`, `QN_EVENTCHECK`, `QN_REALCHECK` | [self-check modes](#self-check-modes) | `src-tauri/src/modes.rs` |
| `QN_RECORD_DIR` | where `QN_RECORD` writes, instead of `apps/desktop/e2e/fixtures/` | `src-tauri/src/checks/record.rs` |
| `QN_BRIDGE` | port of [the bridge](#the-bridge) | `src-tauri/src/lib.rs`, `bridge.rs` |
| `QN_CATALOG_URL` | with the bridge only: FDSN event service for the earthquake catalogue | `src-tauri/src/shell.rs` |
| `QN_SYNGINE_URL` | with the bridge only: Syngine service for the W phase | same |
| `QN_DISCORD_API_BASE` | with the bridge only: mock server that takes the place of `https://discord.com` | same |
| `QN_NTP_SERVER` | with the bridge only: time server | `src-tauri/src/lib.rs` |
| `RUST_LOG` | log filter, such as `qn_net=debug`; also prints the log to the terminal | `src-tauri/src/logging.rs` |

### Read by the frontend tools

| Name | What it does | Read by |
|---|---|---|
| `QN_BROWSER` | `webkit` to test in WebKit; Chromium otherwise | `playwright.config.ts` |
| `QN_E2E_PORT` | port of the test server (default 4173), for runs side by side | `playwright.config.ts`, `vite.config.ts` |
| `QN_REAL` | bridge URL; adds the tests in `e2e/real/` | `playwright.config.ts`, `e2e/real/` |
| `QN_E2E_SMOKE` | `1` confines Playwright to the offline recorded-frame subset (`e2e/real-frames.spec.ts`) | `playwright.config.ts` |
| `QN_SHOTS_DIR` | folder for screenshots, instead of one under `test-results/` | several files in `e2e/` |
| `QN_WORKSPACE_SHOTS` | folder; turns on the screenshots of `workspace.spec.ts` | `e2e/workspace.spec.ts` |
| `MAP_SHOTS` | `1` adds `map-shots.spec.ts`, which loads real map tiles from production servers | `playwright.config.ts` |
| `CARGO_TARGET_DIR` | cargo's build folder; `bun run tauri` reads a relative path from `apps/desktop` | `scripts/tauri.mjs` |

### Rewrite stored results

| Name | What it does | Read by |
|---|---|---|
| `QN_BLESS` | set: writes the stored Discord messages and `judge_bits.txt` again | `qn-engine/src/discord/embed.rs`, `qn-pipeline/tests/judge_bits.rs` |
| `QN_UPDATE_GEIGER_SNAPSHOT` | set: writes the stored locations again; run it once in debug and once with `--release` | `qn-locate/tests/locate_bitwise.rs` |
| `QN_GEIGER_SNAPSHOT_PATH` | another file for the stored locations | same |
| `QN_WRITE_FIXTURE` | set: writes the W phase fixture again (test `syngine_conventions`; network) | `qn-engine/tests/wphase_parity.rs` |
| `QN_REPORT_DUMP_DIR` | folder; the report tests save their pictures there, to be looked at | `qn-report/src/render.rs`, `render/intensity_report.rs`, `render/tsunami/tests.rs`; `qn-engine/src/service/report.rs`, `intensity_report.rs` |
| `QN_QUAKEML_OUT` | file; the QuakeML tests save their document there | `qn-pipeline` (`quakeml.rs`, `tests/e2e_synthetic.rs`) |
| `QN_GF_SOURCE`, `QN_GF_TARGET` | the plain Green's functions to read, and the file `pack_store` writes the compact ones to | `qn-magnitude/src/cmt.rs`, `gf_compact.rs` |

### Read by the tests

| Name | What it does | Read by |
|---|---|---|
| `QN_JMA_ACC_DIR` | folder of JMA strong-motion CSV files | `qn-engine` (`jma_magnitudes`, `src/regional_check.rs`) |
| `QN_JMA_VERBOSE` | set: prints more | `qn-engine/tests/jma_magnitudes.rs` |
| `QN_DIAG_DIR` | folder of the Kumamoto records | `qn-engine/tests/kumamoto_mw_diag.rs` |
| `QN_DIAG_OUT`, `QN_DIAG_PICKS`, `QN_DIAG_ORIGIN` | folder for the output; file of picks; origin as `time,lat,lon,depth` | same |
| `QN_MD2_MSEED` | miniSEED file to diagnose | `qn-engine/tests/md2_noise_diag.rs` |
| `QN_MD2_OUT`, `QN_MD2_VERBOSE` | folder for fetched records and output; set: prints more | same |
| `QN_PARITY_CACHE` | folder that keeps what was fetched, so that later runs need no network | `qn-engine` (`mwp_parity`, `wphase_parity`, `md2_noise_diag`) |
| `QN_PARITY_VERBOSE` | set: prints the result of every channel | `qn-engine` (`mwp_parity`, `wphase_parity`) |
| `QN_PARITY_ONLY`, `QN_WPHASE_MAX_DEG` | list of event ids to run; greatest station distance in degrees | `qn-engine/tests/wphase_parity.rs` |
| `QN_DEPTH_PHASE_CACHE` | folder that keeps what was fetched | `qn-pipeline/tests/depth_phase_real.rs` |
| `QN_GDMS_HOUR` | `<surface.mseed>:<borehole.mseed>`, one hour of the gdms-eq archive | `qn-pipeline/tests/e2e_gdms.rs` |
| `QN_SPAN` | span to pick in, in seconds from the start of the fixture's window (default `-1560,2760`) | same |
| `QN_QC_RECORDS` | list of record files to judge | `qn-pipeline/src/qc.rs` |
| `QN_QC_CUT`, `QN_QC_NSLC`, `QN_QC_CHANGES` | time range `t0,t1`; list of channels; set: prints only the changed verdicts | same |
| `QN_MARCH_GRID` | grid to time, as `nx,ny,nz` (default `161,161,48`) | `qn-velocity/tests/march_bitwise.rs` |
| `QN_DEBUG` | set: prints each fit (test `recovers_a_known_tensor`, not ignored) | `qn-magnitude/src/wphase.rs` |

`qn-engine/src/live_replay.rs` replays real earthquakes through the automatic monitor and the review desk's picker,
and counts how many clear arrivals each one finds. Its variables all start with `QN_LIVEPICK_`:

| `QN_LIVEPICK_…` | What it does |
|---|---|
| `DIR` | folder that keeps the records (required) |
| `ONLY`, `VARIANTS` | lists of the time windows and of the variants to run; all by default |
| `LIVE`, `DESK`, `FAR` | `0` leaves out the monitor, the desk's picker, or the picks at added global stations |
| `OUTER` | `0` leaves out the search for earthquakes outside the network |
| `OUTER_MINP`, `OUTER_RMS`, `OUTER_MARGIN` | other limits for that search: stations with P, residual RMS, likelihood margin |
| `TOLP`, `TOLFRAC` | other tolerances when picks are matched to a location: seconds at zero travel time, and growth with travel time |
| `VERTICAL` | `half` or `all` of the stations keep only the vertical |
| `LATENCY` | `low` delivers packets after 2–8 s instead of 30–60 s |
| `IMPAIR` | `drop:<share>,late:<share>` loses or delays that share of the packets |
| `VERBOSE`, `EXPLAIN` | `1` prints more; `1` says why an earthquake was missed |
| `JUDGED` | `1` prints the candidates that were judged, `2` also the arrivals of each event |

### Read by the hooks and the release tools

| Name | What it does | Read by |
|---|---|---|
| `QN_PREPUSH_FAST` | `1` skips the Rust tests before a push | `.githooks/pre-push` |
| `QN_SEMVER` | version to write, instead of the one derived from git | `tool/release/version.sh` |
| `QN_DISCORD_LIMIT` | longest text of the Discord announcement (default 4096) | `tool/release/discord.py` |
| `QN_EMOJI_WINDOWS`, `QN_EMOJI_MACOS`, `QN_EMOJI_LINUX` | emoji for each system in that announcement | same |
| `QN_RELEASE_JSON`, `QN_ASSETS_JSON` | file to read instead of asking GitHub, to try the script | `tool/release/discord.py`, `manifest.py` |

`version.sh` prints `QN_LABEL`, `QN_TRAIN`, `QN_SEMVER`, `QN_CODE` and `QN_DATE` for the workflows to use. Names
such as `__QN_ENGINE` and `__QN_MAP` in the page are global variables for the tests, not environment variables.

## Data tools

The scripts in `tool/data/` rebuild files in the repository from public data. They need Python 3 and the network;
those of the tsunami data need some packages and files that you download first.

| Script | Builds | From |
|---|---|---|
| `build_basemap.py` | `assets/map/basemap.bin`, the map of the report pictures; the Taiwan layers are kept as they are | Natural Earth |
| `build_station_catalog.py` | `data/stations-global.tsv.gz`, the list of stations worldwide | EarthScope and GEOFON station services |
| [`default_depth/build.py`](../tool/data/default_depth/README.md) | `assets/depth/default_depth_0p5.csv.gz`, the usual depth of earthquakes in each region | USGS earthquake catalogue |
| [`tsunami/*.py`](../tool/data/tsunami/README.md) | [`data/tsunami/`](../data/tsunami/README.md), the depths, slabs, tide gauges and coasts of the tsunami simulation | GEBCO, USGS Slab2, JMA, IOC, NOAA |

The compact Green's functions in `assets/gf/` are made by the ignored test `pack_store` in
`crates/qn-magnitude/src/gf_compact.rs`.

## Snapshots and releases

A push to `main` publishes a snapshot, such as `26w50a`, when a commit since the last published snapshot has a
changelog entry for users. `tool/release/since.sh` finds that snapshot, so the note of the next one also has the
changes of a snapshot whose build failed. A release is made by pushing a tag such as `v26.1`: the workflow builds
it as a draft, and a person publishes it. Version numbers come from `tool/release/version.sh` and are never edited
by hand.
[commit.md](../commit.md) (in Chinese) has the names, the changelog format and the rules.
