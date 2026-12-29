# Architecture

How QuakeNeko is built up, and how data moves through it. Start here if you are new to the code.

QuakeNeko is a desktop app with three parts:

- the **engine**, a set of Rust crates that receive, store, process and locate;
- the **shell**, a thin Tauri 2 program (`apps/desktop/src-tauri`) that owns the windows and passes
  messages between the engine and the pages;
- the **page**, a React app (`apps/desktop/src`) that runs in the webview of each window.

## The rule

**The page only displays.** Data, time, signal processing, picking, location and magnitudes live in
Rust. The page sends what the user wants and the size of its plots, and draws what Rust returns. It
never decides what data exists, what is missing, or what time it is.

The rule has a reason. When two places work out the same thing they disagree sooner or later, and in
this program that means a trace drawn at the wrong time or a gap shown where there is data.

A second rule follows from the first: the product shows recorded data only. It has no demo mode and
no synthetic source. The one exception is the [tsunami simulation](#tsunami-simulation), which the user
starts. It has a window of its own, every screen and picture of it says that it is a simulation and no
warning, and nothing of it gets into the data, the events or the notifications.

## Crates

The libraries under `crates/` form layers. A crate depends only on those above it in this table.

| Crate | What it does | Uses |
|---|---|---|
| `qn-core` | shared types (channel, trace, buffer, station, pick, origin, event), geometry, time, the `TravelTimeModel` trait | – |
| `qn-store` | the settings database: sections, migrations, change notices, archives | – |
| `qn-mseed` | reads and writes miniSEED 2 and 3 | core |
| `qn-dsp` | filters, spectra, response removal, simulated seismographs, intensity measures | core |
| `qn-velocity` | travel times: layered models, 3-D tables, global tables, the travel-time catalogue | core |
| `qn-locate` | earthquake location by Geiger's method, with errors and quality | core |
| `qn-tsunami` | simulates a tsunami: the fault and the motion of the sea floor, the depths, eight shallow-water models, gauges and coasts | core |
| `qn-report` | draws the report pictures (PNG) without a GUI | core |
| `qn-net` | SeedLink, FDSN, Winston and Earthworm, Syngine and NTP clients | core, mseed |
| `qn-magnitude` | all magnitude types, the regional moment tensor, the W phase | core, dsp |
| `qn-picker` | PhaseNet, the guided picker for distant earthquakes, polarity | core, dsp |
| `qn-pipeline` | puts these together: grouping, picking, association, location, magnitudes, the auto monitor, event files | core, dsp, magnitude, velocity, locate, picker |
| `qn-engine` | the application: sources, buffers, drawing data, events, settings, notifications | all of the above |
| `quakeneko-desktop` | the shell | core, net, engine |

`qn-engine` knows nothing of Tauri or of any window, so its tests run without a GUI. Every crate
below it is a plain library: a call takes data and returns a result. Only the network clients, the
settings store and the builder of the 3-D travel-time tables start threads that outlive a call.

The travel-time models are data, not code. `assets/traveltime/catalog.toml` lists each one with its
file, its region and what it is used for, and `qn_velocity::catalog` loads them all the same way.
Its [README](../assets/traveltime/README.md) says how to add one.

## From the network to a pixel

```text
server ──► qn-net client thread ──► engine thread ──► shell thread ──► page
           decodes miniSEED         ChannelStore      qn-frames        frame decoder
                                    viewport          held frame       FrameStore
                                    columns, frame    per window       WebGL2
```

1. **Discovery.** For each SeedLink source the engine asks the server for its stream list
   (`INFO STREAMS`) and picks the channels that match the source's filter. The list is cached in the
   settings database for 6 hours, or 5 minutes for a server with at most 500 streams.
2. **Streaming.** `qn_net::seedlink` speaks SeedLink 4.0 and falls back to 3.x. There is one
   connection per server (`host:port`), which carries the channels of all sources on that server,
   because servers limit the connections they accept from one address. A new connection resumes each
   station after its last packet. Winston, Earthworm and FDSN sources cannot push, so the engine
   polls them.
3. **Storing.** A packet arrives at the engine thread as a `Trace` and goes into the
   [`ChannelStore`](#data-store-and-coverage). Only the samples that were new are passed on to the
   viewports, the helicorders and the auto monitor.
4. **Asking for what is missing.** Every 200 ms the engine compares what the windows show with what
   it holds, and requests the holes from the archives. The replies go into the same store.
5. **Drawing data.** A *viewport* is what one plot shows: its rows, time span, filter and width in
   pixels. For each viewport that changed, the engine reduces the samples to one minimum and maximum
   per pixel column and packs all rows into one binary frame.
6. **Delivery.** The shell sends the frame, unchanged, to the page that draws the viewport. It keeps
   the latest frame, so a page that opens later has something to draw at once.
7. **Drawing.** The page decodes the frame (`src/engine/frame.ts`), keeps it outside React
   (`src/state/frames.ts`), and draws it with WebGL2 (`src/wave`), or with Canvas 2D where WebGL2 is
   not available.

Everything that is not a waveform reaches the page as a *notice*, a JSON message with a type. See
[STATE.md, "Notices"](STATE.md#notices).

## From a pick to a magnitude

There are three ways to an event, and they share the code in `qn-pipeline`.

| | By hand | Auto-pick | Auto monitor |
|---|---|---|---|
| Runs in | a manual window | a manual window | the live engine |
| Started by | a pick placed, moved or changed | the user | every 30 s (a setting), or sooner when stations trigger |
| Picks from | the user | PhaseNet, over the chosen time span | PhaseNet, on the live data |
| Thread | `qn-analysis` | `qn-analysis` | `qn-monitor` |
| Result | the current event | new and updated events in the workspace | automatic events, files, alerts, Discord |

**By hand.** The page sends `event_command` for each edit. The engine's `EventSession` owns the picks
and events and the undo history. It applies the edit, marks the origin as stale and sends the new
state as an `event` notice. When the picks, the model or the station terms have not changed for 5 s,
the page asks for a location. The engine locates and measures on the analysis thread and sends the
result as another `event` notice.

**Automatically.** Channels are grouped into one three-component instrument per station. PhaseNet
picks each one. The association searches for a source that explains a set of picks, locates it, and
accepts it when a likelihood ratio favours an earthquake over chance. Magnitudes follow.
[ASSOCIATION.md](ASSOCIATION.md) describes this step.

**The monitor's wake-up.** An STA/LTA detector watches the arriving packets and starts a monitor
cycle early when at least two stations trigger within 30 s. It makes no picks.

**Magnitudes have no button.** A manual window measures them again when something they read changes:
the origin, the picks, the responses or the waveforms (`service/magnitude_due.rs`). This includes the
W phase inversion, whose Green's functions are fetched from Syngine and kept on disk. The monitor
measures the events that a cycle created or changed.

**After the event.** It is saved as JSON, exported (`event_ops.rs`), or drawn as a picture by
`qn-report`. The live monitor also posts its reports to Discord, from a thread of its own, so a slow
answer delays nothing.

The intensity map works on the same data in another way: for one time window, it calibrates every
station held and reads its intensity on the chosen scale (`intensity_map.rs`), off the engine thread.

The methods, their sources and their limits are in [SEISMOLOGY.md](SEISMOLOGY.md).

## Tsunami simulation

```text
request ──► resolve ──► depths ──► sea floor ──► solver ──► gauges, coast ──► fields, picture
page        qn-tsunami  packs,     Okada         one of     stations, zones   page, qn-report
                        tiles                    8 models
```

A **request** is the form of the page: what the user typed or an event gave, and blanks. `resolve`
settles every blank and says where each value came from, so the page can show what a run will use
before it starts. `qn_tsunami::run` does the rest. It is a plain function that tells its progress and
looks at a flag to stop.

`crates/qn-engine/src/tsunami.rs` runs it. The simulations belong to the live engine but do not go
through its thread: a command reads or changes a list behind a lock that nobody holds for long. One
simulation runs at a time and the others wait. The solver has a thread pool of its own with two fewer
threads than the machine has fast cores, so that the monitor and the interface keep theirs.

- **Data.** Five files (plates, stations, coasts, coarse depths) are fetched once, when the window
  opens. Their checksums are compared each time the app reads them, and a damaged file is fetched again.
  Only the depths of the whole Earth are indispensable; without another file a run knows less, and the
  page says which is not there. Depths finer than theirs come from GEBCO's server in tiles, for the grids
  of a run, and are kept. Without a network a run takes coarser depths and says so. An attempt to
  download ends when nothing came for 20 s.
- **Time left.** It is measured, not assumed: the rate of the last steps, and for models that leave
  out still water also how the part they work on grows. It is blank until 0.25 s of work was seen, and
  when nothing moved for 3 s.
  The cost before the start comes from the last run of the same model.
- **Results.** They stay in memory until the run is closed. The page gets the numbers as JSON and each
  field as a picture in Web Mercator, thinned to at most 1600 pixels a side; the report picture is
  drawn from the full fields.

What the page and the shell exchange is in
[STATE.md, "Tsunami simulations"](STATE.md#tsunami-simulations).

## Threads and windows

One process holds one live engine and one engine per manual window. The other windows have none:
helicorder and analysis windows use the engine of the window that opened them, and the tsunami window
uses the live one. The table of windows is in
[STATE.md, "The shell hub"](STATE.md#the-shell-hub).

**One thread owns the data.** The engine thread (`qn-engine`, in `service.rs`) owns the channel store,
the viewports, the workspace and the sources. No lock guards them. All other threads send it
messages, and it must never wait for the network or for a long calculation.

| Thread | How many | Work |
|---|---|---|
| `qn-engine` | one per engine | owns the data; a tick every 200 ms |
| `qn-fetch-<i>` | four per engine | archive requests, stream lists, station metadata, the earthquake catalogue |
| `qn-analysis` | one per engine | auto-pick, location, magnitudes |
| `qn-monitor` | one per engine | one cycle of the auto monitor at a time |
| `seedlink` | one per server | the connection and miniSEED decoding |
| `qn-intensity`, `qn-report` | as needed | the intensity map; report pictures |
| `qn-tsunami`, `qn-tsunami-<i>` | one with its pool, while simulations run or wait | the [tsunami simulation](#tsunami-simulation) |
| `qn-tsunami-data` | one, while the data is fetched | the files that every simulation needs |
| `qn-discord` | one, from the first report on | delivery to Discord |
| `qn-sntp`, `qn-store-watch`, `qn-tt3d` | one per process | the clock; changes of the settings file by another process; 3-D travel-time tables, while any are to be built |
| `qn-frames` | one per engine, in the shell | frames and notices to the pages |
| `qn-shared` | one, in the shell | settings changes to all windows |
| `qn-memory` | one, in the shell | reads the app's memory once a second ([Memory](#memory)) |

To add slow work, make it a job for one of these threads and handle its result as a message. A
calculation that reads waveforms gets traces that share the store's samples (`qn_core::Samples`):
nothing is copied until one side writes.

## Data store and coverage

`crates/qn-engine/src/store.rs` has one `ChannelStore` per engine and in it one buffer per channel.
Live packets, archive replies and opened files all go into that buffer. Do not add a second one: when
live and archive data are kept apart, one can hold samples the other does not know of, and they are
neither drawn nor fetched.

**Coverage** says, for any span of a channel, what is known about it. The page draws exactly this.

| State | Meaning |
|---|---|
| `Held` | the samples are in the buffer |
| `Loading` | a request is on its way |
| `Empty` | the archive answered and has nothing |
| `Failed` | the request failed; it is repeated after a wait |
| `AwaitingLive` | the last 180 s of a live channel, which may still arrive |
| `Unknown` | not held, and not asked for |

`Held` is always read from the buffer. A **ledger** beside the buffer records only what the buffer
cannot say: requests under way, empty answers and failures. So a span that is called held can always
be drawn, and `coverage_matches_buffer_under_random_operations` tests that.

- **One scheduler.** `ChannelStore::next_requests` is the only code that decides what to fetch for a
  window. It takes the visible spans of all plots, subtracts what is held or in the ledger, and cuts
  the rest into 10-minute pieces of at most 8 channels, with 4 requests at a time. A history query,
  the polling of a source and the monitor's backfill ask for spans of their own.
- **Empty answers expire near the present.** Archives lag behind, so an empty answer for the last 15
  minutes is asked again after 60 s.
- **Failures wait** 5 s, then twice as long each time, up to 5 minutes.
- **A clock tear is not a gap.** Packets of a digitiser with an inexact clock do not join exactly. A
  seam under one sample interval (`qn_core::STITCH_TOLERANCE_SAMPLES`) counts as continuous for
  drawing, filtering and coverage.
- **Eviction.** Every 30 s, when the store of the live engine holds more than 512 MiB, it drops the
  oldest samples that neither a plot nor the auto monitor needs. A manual engine drops nothing.

## Memory

Waveforms that are imported or fetched for a range are kept packed (`qn_core::Samples::pack`): the
counts of a digitiser take a quarter to a third of their size as `f32`, and come back exactly. A
file's channels are decoded and packed a few at a time. Three methods read a part and keep nothing:
`read`, `pieces` and `at`. Reading packed samples as a slice unpacks the whole channel and keeps that
until these `Samples` are dropped, so do it only on a clone, one station at a time. Live streams are
not packed, because every packet makes them longer.

The channels of the current event are loaded like those of a viewport, and nothing is drawn for them.

The log window's memory page says what the app takes and what it goes to. Its numbers come from
three places, and its rows add up to the first:

- **What the system counts** for the process (`src-tauri/src/process_memory.rs`): the footprint on
  macOS, the private working set on Windows, private memory and swap on Linux. Mapped files, such as
  the 3-D travel-time tables, do not count: the system drops them when memory is short.
- **What the program holds.** The desktop app counts every allocation. The difference to the first
  number is freed memory that the allocator keeps, and what the system's libraries use. Memory that
  was asked for and never written, or moved out to disk, makes it the other way round: that is a row
  of its own, below zero.
- **What the engines name.** `EngineHandle::memory` adds up the waveforms and what is drawn of them
  (`crates/qn-engine/src/memory.rs`). Held memory that no engine names, such as the work of a pick
  under way, is one row. Name a new large cache there. The kept fields of tsunami simulations are
  named; the arrays of a running solver are not, and the breakdown says that one runs.

The `qn-memory` thread (`src-tauri/src/memory.rs`) keeps three hours of the first two numbers, and
the whole breakdown of the highest one, because the page is usually opened after the fact. An engine
that is reading a file cannot answer at that moment and is asked again for the next 30 s. Each
further GB is written to the log with its breakdown. Once the program has held about the same for
5 s and more than 256 MB of freed memory stays, the thread asks the allocator to give it back
(Windows and Linux; macOS does so by itself).

## Time

`qn_core::Epoch` is an `f64` of UTC seconds since 1970, everywhere. The time zone is only used for
labels.

One clock (`qn_net::NetClock`) is the source of "now" for all engines and windows. It follows an NTP
server, `time.exptech.com.tw` unless the user sets another, with `time.apple.com` as the fallback, and
syncs every 10 minutes.

- Every frame carries the engine's `now`. A live window ends at `now`, and no window, tick or cursor
  goes past it.
- The page moves the plot between two frames with `performance.now()`, counted from the `now` of the
  last frame. `src/engine/clock.test.ts` fails when page code uses `Date.now` or `new Date`.
- Code in the engine takes the time from its `EngineClock`, never from the system. Tests pass a clock
  that they set by hand.

## Rendering contract

- **Columns lie on a fixed grid.** Column `k` covers `[k·dt, (k+1)·dt)` in absolute time, with `dt`
  from a fixed ladder of steps. When the plot scrolls, columns move and are not computed anew. Any
  grid that depends on the window makes the trace flicker.
- **The scale holds.** The amplitude range grows at once, and shrinks only after the smaller range has
  lasted 5 s, and then gradually.
- **Frames are sent on change only.** A frame is made when the window moved, or when samples or
  coverage inside it changed. A viewport gets at most 30 frames per second, a helicorder 2.
- **Frames are binary.** The layout is described at the top of `crates/qn-engine/src/frame.rs`. The
  Rust encoder and the TypeScript decoder are tested against the same files in
  `crates/qn-engine/tests/fixtures/`. A new optional JSON field is left out when absent, so that the
  existing files stay valid; any other change of the layout needs a new version number.
- **Frames may be partial.** An unchanged helicorder line and the old part of a spectrogram are not
  sent again. The page completes them from the frame before, so it has to take in every frame, drawn
  or not. The shell keeps a complete one for pages that open later.
- **A frame must cost little to receive.** While the page is hidden, frames are stored but no pane is
  told (`src/state/frames.ts`). Buffers for the GPU only grow (`src/wave/grow.ts`). The page reports a
  drawn frame (`frame_drawn`) at most once a second. Without these a webview grew to 2.2 GB.
- **Ticks come from Rust**, with their labels. Picks and predicted arrivals are part of the frame.
- **Colours belong to the page.** A spectrogram is sent as power in dB, and the shader applies the
  colour map.

## Where to read more

| Question | Document |
|---|---|
| Who owns a setting, and how do I add one? | [STATE.md](STATE.md) |
| How should it look and behave? | [DESIGN.md](DESIGN.md), [CHARTS.md](CHARTS.md) |
| Which method computes this number? | [SEISMOLOGY.md](SEISMOLOGY.md), [ASSOCIATION.md](ASSOCIATION.md) |
| How do I build, test and debug? | [DEVELOPMENT.md](DEVELOPMENT.md) |

All documents are listed in [README.md](README.md). Within the code, the comment at the top of each
module says what it does and why.
