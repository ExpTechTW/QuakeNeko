<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**跨平台即時地震波形檢視、時頻分析、自動震相挑選、地震定位與 CMT 規模分析桌面工具。**

**繁體中文** • [English](README.en.md) • [日本語](README.ja.md) • [한국어](README.ko.md)

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=%E6%9C%80%E6%96%B0%E7%89%88%E6%9C%AC&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[下載與更新日誌](https://github.com/ExpTechTW/QuakeNeko/releases) • [系統架構](docs/ARCHITECTURE.md) • [設計文件](docs/DESIGN.md) • [Commit 規範](commit.md)

</div>

---

## QuakeNeko 是什麼

**QuakeNeko** 是由 [ExpTech Studio](https://exptech.dev/) 開發的開源跨平台地震分析桌面軟體，以 **Rust + Tauri 2 + React + WebGL2** 打造。

所有訊號處理、濾波、FFT、神經網路震相挑選、3-D 走時定位、規模計算與 CMT 矩心張量反演皆在原生 Rust 引擎（`qn-engine`）執行，前端專注於 60 FPS GPU 渲染與流暢互動，適用於即時地震監測、歷史事件回溯與離線多格式波形分析。

---

## 主要功能

| 模組 | 說明 |
| :--- | :--- |
| **三種獨立視窗模式** | **即時模式**（SeedLink 即時串流＋背景自動監測）、**檔案模式**（獨立視窗匯入離線波形檔）、**歷史模式**（指定時間區間向 FDSN 伺服器撈取歷史波形），可同時開啟互不干擾 |
| **多格式波形匯入** | 支援 MiniSEED 2/3、SAC Binary / Alpha、SEG-Y / SU、ObsPy SLIST / TSPAIR、CWA / GDMS / TSMIP TXT 與通用 CSV / TSV |
| **WebGL2 多通道檢視** | 60 FPS 流暢捲動，支援 **波形 (`W`) / 頻譜 (`S`) / 頻譜圖 (`G`) / 質點軌跡 (`O`)** 單一或全通道切換、一鍵切換全部通道／僅垂直 Z、零相位 Butterworth 濾波器 |
| **頻譜圖配色與 dB 範圍** | 內建 7 種配色（Inferno、**Swarm 經典 Jet**、Viridis、Magma、Plasma、Turbo、灰階），支援即時自動／手動 dB 上下限滑桿與數值調整 |
| **全自動監測與定位** | 整合深度學習 (ONNX) 自動挑選與 STA/LTA 觸發喚醒，每 30 秒掃描 5 分鐘視窗並持續修正；支援台灣 3-D `TW-PS-H14` 與 1-D 走時模型、`gdms-eq` 定位圓、互動式地圖與連續記錄圖（Helicorder） |
| **完整 `gdms-eq` 規模與 CMT** | 支援 **ML**（Shin 1993）、**ML\***（Guan 2020）、**Mw**（Brune ω² 頻譜）、**Mw\***（CMT 矩心張量反演＋SVG 海灘球）、**Mpd**（P 波初期位移）、**Md**（持續時間規模）、**Mj**（日本氣象廳位移規模，坪井 1954）與 IASPEI（2013）遠震規模 **mb**、**mB_BB**、**Ms_20**、**Ms_BB**，並內建台灣區域格林函數庫 |
| **專業報告輸出與管理** | 自動事件以詳細 QuakeML / XML 格式存檔（含初報、更正報、最終報、撤銷報與 `<qn:cmt>` 矩張量），支援單筆刪除與一鍵開啟資料夾 |
| **日誌滾轉與 OTA 更新** | 每日或單檔達 10 MB 自動日誌滾轉（保留 14 天／上限 30 檔，收錄前後端錯誤與 panic）、NTP 網路校時、五語系介面（繁中 / 簡中 / 英文 / 日文 / 韓文）、背景下載 OTA 自動更新 |

---

## 下載與安裝

前往 [GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases) 下載對應作業系統的安裝檔：

| 作業系統 | 架構 | 安裝檔格式 |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon (`aarch64`) / Intel (`x86_64`) | `.dmg` |
| **Windows** | `x64` / `ARM64` | `.exe`（NSIS 安裝程式） |
| **Linux** | `x64` / `ARM64` | `.deb` |

> [!TIP]
> 內建背景 **OTA 自動更新**：有新版本時會在背景自動下載並驗證簽章，您可在頂部列或「設定 → 關於與更新」點一下立即重啟更新，或留待下次啟動時自動替換。

---

## 常用快捷鍵

| 快捷鍵 | 功能 |
| :--- | :--- |
| `⌘G` / `Ctrl+G` | 跳到指定時間 |
| `⌘S` / `Ctrl+S` | 儲存目前事件 |
| `⌘N` / `Ctrl+N` | 新增事件 |
| `⌘Z` / `⇧⌘Z` | 復原 / 重做 |
| `⌘,` / `Ctrl+,` | 開啟設定 |
| `?` | 開啟完整快捷鍵列表 |
| `←` / `→`、`=` / `-` | 波形平移 / 縮放 |
| `End` | 回到即時 |
| `W` / `.` / `G` / `O` | 切換 波形 / 頻譜 / 頻譜圖 / 質點軌跡 |
| `F` | 開關濾波器 |
| `P` / `S` | 標記 P 波 / S 波到時 |
| `C` / `D` / `N`、`0`–`4` | 設定初動極性 / 挑選權重 |

---

## 資料與日誌位置

- **事件與自動定位 XML**：`Documents/QuakeNeko/events/`（自動監測存於 `events/auto/`，可用 `QN_EVENTS_DIR` 覆寫）
- **滾轉日誌資料夾**（可在左側「紀錄」分頁或「設定 → 一般」一鍵開啟，可用 `QN_LOG_DIR` 覆寫）：
  - macOS：`~/Library/Logs/tw.exptech.quakeneko.desktop/`
  - Windows：`%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`
  - Linux：`$XDG_DATA_HOME/tw.exptech.quakeneko.desktop/logs/`
- **CMT 格林函數庫**：隨安裝包內建（亦可用 `QN_GF_STORE` 指定自訂 `GFS1` 或 `GFS2` `.bin.zst` 檔案）

---

## 開發與建置

### 環境需求
- **Rust** `1.95+`（Edition 2024）
- **Bun** `1.2+`
- Linux 建置另需 WebKitGTK / GTK3 開發套件（詳見 [.github/workflows/ci.yml](.github/workflows/ci.yml)）

### 常用指令

```bash
# 啟動桌面端開發模式
cd apps/desktop
bun install
bun run tauri dev

# 前端檢查（Lint / Typecheck / 單元測試 / 建置）
bun run lint
bun run typecheck
bun run test
bun run build

# Rust 工作區檢查與測試（於 repo 根目錄）
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## 專案結構

```text
QuakeNeko/
├── apps/desktop/        # Tauri 2 桌面端外殼（src-tauri）與 React + WebGL2 前端（src）
├── assets/              # 自動挑選 ONNX 模型、台灣速度模型與區域格林函數庫（GFS2）
├── crates/
│   ├── qn-core/         # 共用地震學型別（Trace、Pick、Event、CMT、幾何計算）
│   ├── qn-dsp/          # 訊號處理（Butterworth、FFT、去儀器響應、Wood-Anderson）
│   ├── qn-mseed/        # MiniSEED 2/3 解析器
│   ├── qn-net/          # SeedLink、FDSN（StationXML / Dataselect / Event）、SNTP 校時
│   ├── qn-picker/       # 深度學習 (ONNX) 震相自動挑選器
│   ├── qn-velocity/     # 1-D 與 3-D（TW-PS-H14）走時表引擎
│   ├── qn-locate/       # 網格關聯與 HYPO71 / Geiger 定位器
│   ├── qn-magnitude/    # ML、ML*、Mw、CMT Mw*、Mpd、Md、Mj、mb、mB_BB、Ms_20、Ms_BB 規模計算
│   ├── qn-pipeline/     # 批次與即時自動監測管線、QuakeML / XML 報表
│   └── qn-engine/       # 桌面端非同步引擎、視窗資料快取、多格式匯入與二進位影格編碼
└── docs/                # 架構與設計文件
```

---

## 授權條款

本專案採用 **[GNU Affero General Public License v3.0 (AGPL-3.0-only)](LICENSE)** 授權條款釋出。
