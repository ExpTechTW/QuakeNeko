<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**Cross-platform desktop application for real-time seismic waveform viewing, spectrogram analysis, automatic phase picking, earthquake location, and CMT moment-tensor inversion.**

[繁體中文](README.md) • **English** • [日本語](README.ja.md) • [한국어](README.ko.md)

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=Latest&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[Releases & Changelog](https://github.com/ExpTechTW/QuakeNeko/releases) • [Architecture](docs/ARCHITECTURE.md) • [Design Doc](docs/DESIGN.md) • [Commit Guide](commit.md)

</div>

---

## Overview

**QuakeNeko** is an open-source seismic analysis desktop suite developed by [ExpTech Studio](https://exptech.dev/), built with **Rust + Tauri 2 + React + WebGL2**.

All DSP, filtering, FFTs, neural-network phase picking, 3-D travel-time location, magnitude computation, and Centroid Moment Tensor (CMT) inversion run natively inside the Rust engine (`qn-engine`), while the frontend focuses on 60 FPS GPU rendering and low-latency interactive analysis.

---

## Features

| Area | Highlights |
| :--- | :--- |
| **Three Independent Modes** | **Live Mode** (SeedLink streaming + background auto-monitor), **File Mode** (standalone offline waveform analysis window), and **History Mode** (on-demand FDSN historical query & location) can all run side by side |
| **Multi-Format Waveform Import** | MiniSEED 2/3, SAC Binary / Alpha, SEG-Y / SU, ObsPy SLIST / TSPAIR, CWA / GDMS / TSMIP TXT, and generic CSV / TSV |
| **60 FPS WebGL2 Visualization** | Per-channel or all-channel switching between **Wave (`W`) / Spectra (`S`) / Spectrogram (`G`) / Particle Motion (`O`)**, one-click All-channels / Vertical-Z toggle, and zero-phase Butterworth display filters |
| **Spectrogram Colormaps & dB Scale** | 7 colormaps (Inferno, **classic Swarm Jet**, Viridis, Magma, Plasma, Turbo, Grayscale) with live GPU-side auto/manual dB range sliders and numeric inputs |
| **Automatic Monitoring & Location** | Deep-learning (ONNX) automatic picker + STA/LTA wake trigger scanning a rolling 5-minute window every 30 s, Taiwan 3-D `TW-PS-H14` & 1-D velocity models, `gdms-eq` arrival circles, interactive map, and helicorder |
| **Full `gdms-eq` Magnitudes & CMT** | **ML** (Shin 1993), **ML\*** (Guan 2020), **Mw** (Brune ω² S-wave spectra), **Mw\*** (CMT inversion with bundled Taiwan Green's functions + SVG beachball), **Mpd** (P-wave initial displacement), **Md** (duration magnitude), **Mj** (JMA displacement magnitude, Tsuboi 1954), and the IASPEI (2013) teleseismic **mb**, **mB_BB**, **Ms_20** and **Ms_BB** |
| **Structured XML Bulletins** | Automatic events are saved as detailed QuakeML / XML with revision history (initial, revised, final, withdrawn) and `<qn:cmt>` moment-tensor blocks |
| **Log Rotation & OTA Updates** | Daily + 10 MB rotating file logs (14-day / 30-file retention with panic & frontend error capture), NTP clock sync, 5 UI locales (zh-TW / zh-CN / en / ja / ko), and background signed OTA updates |

---

## Download & Installation

Download prebuilt installers from [GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases):

| OS | Architecture | Installer |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon (`aarch64`) / Intel (`x86_64`) | `.dmg` |
| **Windows** | `x64` / `ARM64` | `.exe` (NSIS) |
| **Linux** | `x64` / `ARM64` | `.deb` |

> [!TIP]
> Built-in **OTA updates** download and verify new snapshots in the background. Restart from the top bar or **Settings → About & updates**, or let it apply automatically on next launch.

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `⌘G` / `Ctrl+G` | Jump to time |
| `⌘S` / `Ctrl+S` | Save current event |
| `⌘N` / `Ctrl+N` | New event |
| `⌘Z` / `⇧⌘Z` | Undo / Redo |
| `⌘,` / `Ctrl+,` | Open Settings |
| `?` | Show all shortcuts |
| `←` / `→`, `=` / `-` | Pan / Zoom waveforms |
| `End` | Jump back to live |
| `W` / `.` / `G` / `O` | Switch Wave / Spectra / Spectrogram / Particle motion |
| `F` | Toggle active filter |
| `P` / `S` | Pick P / S arrival |
| `C` / `D` / `N`, `0`–`4` | Set first-motion polarity / pick weight |

---

## Data & Log Directories

- **Saved & Automatic Event XMLs**: `Documents/QuakeNeko/events/` (`events/auto/` for auto monitor; override with `QN_EVENTS_DIR`)
- **Rotating Log Directory** (one-click open in the **Log** tab or **Settings → General**; override with `QN_LOG_DIR`):
  - macOS: `~/Library/Logs/tw.exptech.quakeneko.desktop/`
  - Windows: `%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`
  - Linux: `$XDG_DATA_HOME/tw.exptech.quakeneko.desktop/logs/`
- **CMT Green's Function Store**: bundled in the application resources (override with `QN_GF_STORE`)

---

## Development & Building

### Prerequisites
- **Rust** `1.95+` (Edition 2024)
- **Bun** `1.2+`
- On Linux: WebKitGTK & GTK3 development packages (see [.github/workflows/ci.yml](.github/workflows/ci.yml))

### Commands

```bash
# Run desktop app in dev mode
cd apps/desktop
bun install
bun run tauri dev

# Frontend checks (lint, typecheck, unit tests, production build)
bun run lint
bun run typecheck
bun run test
bun run build

# Rust workspace checks & tests (from repo root)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## Repository Layout

```text
QuakeNeko/
├── apps/desktop/        # Tauri 2 desktop shell (src-tauri) & React + WebGL2 frontend (src)
├── assets/              # auto-picker ONNX model, Taiwan velocity models, regional GF store (GFS1)
├── crates/
│   ├── qn-core/         # Core seismological types (Trace, Pick, Event, CMT, Spherical geo)
│   ├── qn-dsp/          # DSP (Butterworth, FFT, response removal, Wood-Anderson)
│   ├── qn-mseed/        # MiniSEED 2/3 parser
│   ├── qn-net/          # SeedLink, FDSN (StationXML / Dataselect / Event), SNTP
│   ├── qn-picker/       # deep-learning (ONNX) automatic phase picker
│   ├── qn-velocity/     # 1-D & 3-D (TW-PS-H14) travel-time engine
│   ├── qn-locate/       # Grid associator & HYPO71 / Geiger locator
│   ├── qn-magnitude/    # ML, ML*, Mw, CMT Mw*, Mpd, Md, Mj, mb, mB_BB, Ms_20, Ms_BB calculators
│   ├── qn-pipeline/     # Batch & real-time monitor pipeline, QuakeML / XML reports
│   └── qn-engine/       # Async desktop engine, trace cache, multi-format I/O, binary frames
└── docs/                # Architecture & design documentation
```

---

## License

Licensed under the **[GNU Affero General Public License v3.0 (AGPL-3.0-only)](LICENSE)**.
