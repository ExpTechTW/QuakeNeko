<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**A desktop program to watch seismic waveforms live, pick arrivals, locate earthquakes, and compute their magnitudes and intensities. For macOS, Windows and Linux.**

[繁體中文](README.md) • **English** • [日本語](README.ja.md) • [한국어](README.ko.md)

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=Latest&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[Downloads & changelog](https://github.com/ExpTechTW/QuakeNeko/releases) • [Documents](docs/README.md) • [Commit guide](commit.md)

</div>

---

QuakeNeko is open-source earthquake analysis software by [ExpTech Studio](https://exptech.dev/). It receives live data from seismic stations, finds earthquakes by itself and alerts you. It also fetches past waveforms or opens files you already have, so that you can pick arrivals, locate the event and compute its magnitudes and intensities yourself. The interface is available in Traditional Chinese, Simplified Chinese, English, Japanese and Korean.

![The review desk: map, waveforms, picks, location and magnitudes](.github/assets/screenshots/review.en.webp)

## Download and install

Get an installer from [GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases):

| Operating system | Architecture | Installer |
| :--- | :--- | :--- |
| macOS | Apple Silicon, Intel | `.dmg` |
| Windows | x64, ARM64 | `.exe` |
| Linux (Debian, Ubuntu and relatives) | x64, ARM64 | `.deb` |

There are two kinds of version. A name like `26w50a` is a **snapshot** (a pre-release), published whenever there is a new feature or fix. A name like `v26.1` is a **release**. Each kind updates only to its own kind.

The program looks for an update every 10 minutes, downloads it in the background and checks its signature. Press "Restart to update" in the top bar or in Settings → About & updates to install it now, or let it install at the next start.

## Getting started

1. Start the program. It connects to its two built-in sources (EarthScope and ExpTech Studio), shows the last 10 minutes of stations in Taiwan and starts the auto monitor.
2. Press "Open review desk" in the top bar to open a second window. Under "Data" on the left, choose stations and a time to fetch past waveforms, or drop waveform files on the window.
3. Press "Auto-pick", or point at an arrival and press `P` or `S`. An event can be located from at least 4 picks on 3 stations; 5 seconds after your last change it is located and its magnitudes are computed.
4. Press `⌘S` (`Ctrl+S`) to save. Closing the review desk or quitting asks first when there is unsaved work.

## Two kinds of window

| Window | What it is for |
| :--- | :--- |
| **Live window** | Live waveforms, the auto monitor and earthquake alerts. Picks and events are read-only here |
| **Review desk** (open as many as you like) | Load past waveforms or files, then pick, locate, compute magnitudes and save. Live monitoring goes on undisturbed |

"Review" on an alert or an automatic event opens it in a review desk and fetches its waveforms. On a catalogue earthquake it fetches only the waveforms; you pick and locate it yourself. The helicorder, the intensity analysis of a channel and the log have windows of their own.

![The live window: map, waveforms and an earthquake the auto monitor found](.github/assets/screenshots/live.en.webp)

## Features

### Data sources

| Kind | Supported |
| :--- | :--- |
| Live data | SeedLink (4.0 with servers that offer it, otherwise 3.x), FDSN, Winston Wave Server, Earthworm WaveServerV. Several sources can be connected at once |
| Past data | From FDSN, Winston or Earthworm sources, up to 6 hours at a time; a station without data is asked for at the other enabled FDSN sources |
| Earthquake catalogue | USGS: the last 7 days in the Taiwan region from M 3.0, refreshed every 5 minutes |
| Waveform files | MiniSEED 2/3, SAC (binary and text), SEG-Y, Seismic Unix, ObsPy SLIST / TSPAIR, JMA strong-motion CSV, NIED K-NET / KiK-net CSV, CWA / GDMS / TSMIP text, plain CSV / TSV / numeric text |
| Instrument responses | SEED RESP, SeisComP XML, StationXML; responses from FDSN sources are downloaded automatically |

### Waveforms

- Each row shows the waveform, its spectra, a spectrogram or particle motion; all rows can be switched at once.
- Drag a box on a waveform to zoom in; `Backspace` returns to the previous time range.
- Butterworth band-pass, high-pass and low-pass filters (order 1–20). Past data and files can also be filtered in both directions, which adds no phase delay.
- Seven spectrogram colormaps, Swarm's classic one among them. The dB range is automatic or manual, for all channels or for one.
- Helicorder: hours of one channel, line by line. Double-click a time to open it in a review desk.

![Each station as a spectrogram](.github/assets/screenshots/spectrogram.en.webp)

### Picking and location

- Auto-picking uses the PhaseNet neural network. At stations 1000 km or more from the epicentre it searches around the predicted P time.
- Location uses iterative least squares in the manner of HYPO71, and reports the errors, the azimuthal gap and a quality from A to D.
- Velocity models and travel-time tables for Taiwan (1-D and the 3-D TW-PS-H14), Japan (JMA2001, JMA2020), the USA, Italy and India, and IASP91 and AK135 for the whole Earth.
- "Add global stations" adds up to 30 global broadband stations to a distant earthquake, locates it again and computes the teleseismic magnitudes.

### Magnitudes

| Group | Magnitudes |
| :--- | :--- |
| Local | ML (Shin 1993), ML\* (Guan 2020), Md (coda duration), Mj (Japan Meteorological Agency, Tsuboi 1954) |
| Initial P displacement | Mpd |
| Moment | Mw (S-wave spectra), Mw\* (regional moment tensor inversion in Taiwan), Mww (W phase, with the focal mechanism) |
| Teleseismic | mb, mB_BB, Ms_20, Ms_BB (IASPEI 2013), Mwp, Mwpd |

`≥` marks a saturated magnitude: the true one may be larger. A magnitude that may be inaccurate says why. ML and ML\* are calibrated in Taiwan, Mw\* is computed with a Taiwan crust, and Mj is calibrated in Japan; elsewhere they are for reference only, and the app says so. The methods and their limits are in [docs/SEISMOLOGY.md](docs/SEISMOLOGY.md).

### Intensity

- The map's "Intensity" mode shows each station's intensity over the time range on screen, up to 30 minutes.
- Scales: Taiwan's CWA 2020 and the scale before 2020, Japan's JMA intensity and long-period ground motion classes, the USGS MMI, and China's CSIS.
- "Ground-motion & intensity analysis" of one channel adds PGA, PGV, the Fourier spectrum, response spectra and the H/V spectral ratio.

![Ground-motion & intensity analysis of one channel](.github/assets/screenshots/analysis.en.webp)

### Tsunami simulation

- Open a blank tab from the top bar and fill it in, or choose "Tsunami simulation…" in the menu of an event to start from its hypocentre and mechanism. A place and a moment magnitude are enough; the rest is derived.
- Eight models: TUNAMI-N2 and TUNAMI-F1 (Japan), JAGURS (Japan, Australia), COMCOT (Cornell University, New Zealand), MOST and GeoClaw (USA), Tsunami-HySEA (Spain) and easyWave (Germany). One is suggested for the region of the earthquake. They are written anew from the published papers and are not the institutes' own programs.
- Depths are GEBCO 2026. A run shows its progress and the time left. The result has the highest waves, arrivals, an animation, currents, stretches of coast and the records at tide gauges.
- The shared picture lists every parameter and where it came from, and marks those that were not filled in.
- It is a simulation, not a tsunami warning. Follow the official ones.

![Tsunami simulation: the highest waves and the stretches of coast](.github/assets/screenshots/tsunami.en.webp)

### Auto monitor and notifications

- By default it analyses the last 5 minutes every 30 seconds, and sooner when several stations shake at the same time. An event is revised as data arrive, and in the end is final or withdrawn.
- A new earthquake plays a sound and brings the window to the front. From a magnitude you set (3.0 by default) it also sends a system notification and shows an alert in the window.
- It can post to up to 5 Discord webhooks, each with its own magnitude threshold, with a picture of the location report. The posts are always in Traditional Chinese.
- Closing the window keeps the monitor running in the system tray; this can be turned off in Settings.

### Sharing and backup

- The location report, the intensity map and the intensity analysis can be saved as PNG or copied to the clipboard; the first two are 1920×1080 and always in Traditional Chinese.
- Events export as QuakeML 1.2, HYPO71 or JSON.
- Settings → Backup writes your settings to one file that another computer can import. Discord webhook URLs are never written to it.

## Keyboard shortcuts

`⌘` on macOS, `Ctrl` on Windows and Linux. Press `?` for the whole list, where you can also change them.

| Key | Action | Window |
| :--- | :--- | :--- |
| `⌘G` | Go to a time | both |
| `⌘S` | Save the current event | both |
| `⌘,` | Settings | both |
| `←` `→` / `=` `-` | Pan / zoom the waveforms | both |
| `W` `.` `G` `O` | Waveform, spectra, spectrogram, particle motion | both |
| `F` | Filter on or off | both |
| `End` | Back to live | live window |
| `P` `S` | Mark P or S at the pointer | review desk |
| `C` `D` `N` | First motion up, down, unknown | review desk |
| `0`–`4` | Weight of the pick (0 is best) | review desk |
| `⌘N` | New event | review desk |
| `⌘Z` / `⇧⌘Z` | Undo / redo | review desk |

## Where files are

| What | Where |
| :--- | :--- |
| Saved events (JSON) | `Documents/QuakeNeko/events/` |
| Automatic events (QuakeML) | `Documents/QuakeNeko/events/auto/` |
| Logs | macOS `~/Library/Logs/tw.exptech.quakeneko.desktop/`<br>Windows `%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/logs/` |
| Settings (`quakeneko.db`) | macOS `~/Library/Application Support/tw.exptech.quakeneko.desktop/`<br>Windows `%APPDATA%\tw.exptech.quakeneko.desktop\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/` |

A new log file starts every day or at 10 MB; logs are kept for 7 days, at most 30 files. Settings → General shows where the event and log folders are, and opens the log folder. The Memory tab of the log window shows how much memory the app takes, now and at its highest, and what for.

## Development

QuakeNeko is written in Rust (`crates/`), Tauri 2 and React (`apps/desktop/`). You need [mise](https://mise.jdx.dev/), which installs the Rust and Bun versions named in `mise.toml`; Linux also needs some system packages.

```bash
mise install
cd apps/desktop
bun install
bun run tauri dev
```

[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) covers the setup, tests, environment variables and releases; [docs/README.md](docs/README.md) lists the other documents.

## License

Released under the [GNU Affero General Public License v3.0 (AGPL-3.0-only)](LICENSE). The sources and licences of the velocity models, travel-time tables and fonts are in [assets/README.md](assets/README.md).
