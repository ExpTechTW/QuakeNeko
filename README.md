<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**即時看地震波形、挑選到時、定位地震並計算規模與震度的桌面軟體。支援 macOS、Windows 與 Linux。**

**繁體中文** • [English](README.en.md) • [日本語](README.ja.md) • [한국어](README.ko.md)

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=%E6%9C%80%E6%96%B0%E7%89%88%E6%9C%AC&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[下載與更新日誌](https://github.com/ExpTechTW/QuakeNeko/releases) • [說明文件](docs/README.md) • [Commit 規範](commit.md)

</div>

---

QuakeNeko 是 [ExpTech Studio](https://exptech.dev/) 開發的開源地震分析軟體。它接收地震站的即時資料，自動找出地震並通知你；也能取回過去的波形或開啟你手上的檔案，讓你自己挑選到時、定位、計算規模與震度。介面有繁體中文、簡體中文、英文、日文與韓文。

![審閱台：地圖、波形、挑選、定位與規模](.github/assets/screenshots/review.zh-TW.webp)

## 下載與安裝

到 [GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases) 下載：

| 作業系統 | 架構 | 安裝檔 |
| :--- | :--- | :--- |
| macOS | Apple Silicon、Intel | `.dmg` |
| Windows | x64、ARM64 | `.exe` |
| Linux（Debian、Ubuntu 系列） | x64、ARM64 | `.deb` |

版本有兩種：`26w50a` 這類名稱是**快照版**（pre-release），有新功能或修正就會發佈；`v26.1` 這類是**正式版**。各自只會更新到同一種版本。

程式每 10 分鐘檢查一次更新，在背景下載並驗證簽章。按頂部列或「設定 → 關於與更新」的「重啟更新」立即安裝，或等下次啟動時自動安裝。

## 開始使用

1. 開啟程式。它會連到內建的兩個資料來源（EarthScope 與 ExpTech Studio），顯示台灣測站最近 10 分鐘的波形，並開始自動監測。
2. 按頂部列的「開啟審閱台」另開一個視窗。在左側「資料」選擇測站與時間撈取歷史波形，或直接把波形檔拖進來。
3. 按「自動挑選」，或把游標移到到時處按 `P` 或 `S`。有 4 筆以上挑選、涵蓋 3 個以上測站就能定位；最後一次修改 5 秒後會自動定位並計算規模。
4. 按 `⌘S`（`Ctrl+S`）儲存。關閉審閱台或結束程式時若有未儲存的內容，會先詢問。

## 兩種視窗

| 視窗 | 用途 |
| :--- | :--- |
| **即時視窗** | 即時波形、自動監測與地震警報。挑選與事件只能看，不能改 |
| **審閱台**（可開多個） | 載入歷史波形或檔案，挑選、定位、計算規模並儲存。不影響即時監測 |

在警報或自動事件上按「審閱」，會在審閱台開啟該事件並取回波形；目錄地震則只取回波形，由你自己挑選與定位。連續記錄圖（Helicorder）、單一頻道的震度分析與執行紀錄各有自己的視窗。

![即時視窗：地圖、波形與自動偵測到的地震](.github/assets/screenshots/live.zh-TW.webp)

## 功能

### 資料來源

| 種類 | 支援 |
| :--- | :--- |
| 即時資料 | SeedLink（伺服器支援時用 4.0，否則用 3.x）、FDSN、Winston Wave Server、Earthworm WaveServerV。可同時連多個來源 |
| 歷史資料 | 從 FDSN、Winston 或 Earthworm 來源撈取，一次最多 6 小時；沒有資料的測站會改向其他已啟用的 FDSN 來源查詢 |
| 地震目錄 | USGS 最近 7 天台灣地區 M 3.0 以上的地震，每 5 分鐘更新 |
| 波形檔 | MiniSEED 2/3、SAC（二進位與文字）、SEG-Y、Seismic Unix、ObsPy SLIST / TSPAIR、日本氣象廳（JMA）強震 CSV、NIED K-NET / KiK-net CSV、CWA / GDMS / TSMIP 文字檔、一般 CSV / TSV / 文字數值檔 |
| 儀器響應 | SEED RESP、SeisComP XML、StationXML；FDSN 來源的響應會自動下載 |

### 波形

- 每一列可切換波形、頻譜、頻譜圖或質點運動，也可一次切換全部。
- 在波形上拖曳框選即可放大；`Backspace` 回到上一個時間範圍。
- Butterworth 帶通、高通、低通濾波（1–20 階）。歷史與檔案波形可用沒有相位延遲的雙向濾波。
- 頻譜圖有 7 種配色，含 Swarm 的經典配色；dB 範圍可自動或手動，也可各頻道分開設定。
- 連續記錄圖：以多行顯示一個頻道數小時的波形；點兩下即在審閱台開啟該時段。

![以頻譜圖顯示各測站](.github/assets/screenshots/spectrogram.zh-TW.webp)

### 挑選與定位

- 自動挑選使用 PhaseNet 神經網路；距震央 1000 km 以上的測站，依預測的 P 波時間尋找到時。
- 定位採用 HYPO71 式的反覆最小平方法，列出誤差、方位角間隙與 A–D 品質等級。
- 速度模型與走時表：台灣（1-D 與 3-D TW-PS-H14）、日本（JMA2001、JMA2020）、美國、義大利、印度，以及全球的 IASP91 與 AK135。
- 「加入全球測站」替遠方地震補上最多 30 個全球寬頻測站，再重新定位並計算遠震規模。

### 規模

| 類別 | 規模 |
| :--- | :--- |
| 地方規模 | ML（Shin 1993）、ML\*（Guan 2020）、Md（尾波持續時間）、Mj（日本氣象廳，坪井 1954） |
| P 波初期位移 | Mpd |
| 地震矩規模 | Mw（S 波頻譜）、Mw\*（台灣的區域矩張量反演）、Mww（W 相位，含震源機制） |
| 遠震規模 | mb、mB_BB、Ms_20、Ms_BB（IASPEI 2013）、Mwp、Mwpd |

已飽和的規模會標示 `≥`，表示實際可能更大；可能不準的規模會附上原因。ML 與 ML\* 以台灣資料校正，Mw\* 以台灣地殼計算，Mj 以日本資料校正，在其他地區僅供參考，畫面會註明。計算方法與限制見 [docs/SEISMOLOGY.md](docs/SEISMOLOGY.md)。

### 震度

- 地圖的「震度」模式顯示各測站在該時段的震度，時段最長 30 分鐘。
- 分級可選：台灣 CWA 2020 與 2020 年以前的舊制、日本 JMA 震度與長週期地震動階級、美國 USGS MMI、中國 CSIS 烈度。
- 單一頻道的「進階地動與震度分析」另有 PGA、PGV、傅立葉譜、反應譜與 H/V 頻譜比。

![單一頻道的進階地動與震度分析](.github/assets/screenshots/analysis.zh-TW.webp)

### 海嘯模擬

- 從頂部列開啟空白分頁自行填寫，或在事件選單按「海嘯模擬…」帶入該地震的震源與機制。只要位置與矩規模就能計算，其餘由程式推導。
- 8 種模式：TUNAMI-N2、TUNAMI-F1（日本）、JAGURS（日本、澳洲）、COMCOT（美國康乃爾大學、紐西蘭）、MOST、GeoClaw（美國）、Tsunami-HySEA（西班牙）、easyWave（德國），並依震央位置建議一種。這些都是依公開論文重新撰寫，不是原機構的程式。
- 海底地形為 GEBCO 2026，計算時顯示進度與剩餘時間；結果有最大波高、到時、波場動畫、流速、沿岸分區與測站波形。
- 分享圖片列出全部參數及其來源，沒有填寫的會標明。
- 這是模擬，不是海嘯警報；防災請以官方發布為準。

![海嘯模擬：最大波高與沿岸分區](.github/assets/screenshots/tsunami.zh-TW.webp)

### 自動監測與通知

- 預設每 30 秒分析最近 5 分鐘的資料；測站同時出現明顯震動時會提早分析。事件隨新資料修正，最後定案或撤銷。
- 定位到新地震時播放提示音並把視窗帶到最前；規模達到門檻（預設 3.0）時另發系統通知，並在視窗內顯示警報。
- 可發到最多 5 個 Discord webhook，每個有自己的規模門檻；訊息附定位報告圖片，文字一律為繁體中文。
- 關閉視窗後仍在系統匣繼續監測，可在設定中關閉。

### 分享與備份

- 定位報告、震度分布圖與震度分析都能存成 PNG，或複製到剪貼簿；前兩者為 1920×1080，文字一律為繁體中文。
- 事件可匯出為 QuakeML 1.2、HYPO71 或 JSON。
- 「設定 → 備份」把設定匯出成一個檔案，可在其他電腦匯入。Discord webhook URL 不會寫入該檔。

## 常用快捷鍵

macOS 用 `⌘`，Windows 與 Linux 用 `Ctrl`。按 `?` 可看完整列表並修改。

| 按鍵 | 功能 | 視窗 |
| :--- | :--- | :--- |
| `⌘G` | 跳到指定時間 | 兩者 |
| `⌘S` | 儲存目前事件 | 兩者 |
| `⌘,` | 設定 | 兩者 |
| `←` `→` / `=` `-` | 平移 / 縮放波形 | 兩者 |
| `W` `.` `G` `O` | 波形、頻譜、頻譜圖、質點運動 | 兩者 |
| `F` | 開關濾波 | 兩者 |
| `End` | 回到即時 | 即時視窗 |
| `P` `S` | 在游標處標記 P 波、S 波 | 審閱台 |
| `C` `D` `N` | 初動向上、向下、不明 | 審閱台 |
| `0`–`4` | 挑選的權重（0 最好） | 審閱台 |
| `⌘N` | 新事件 | 審閱台 |
| `⌘Z` / `⇧⌘Z` | 復原 / 重做 | 審閱台 |

## 檔案位置

| 內容 | 位置 |
| :--- | :--- |
| 儲存的事件（JSON） | `文件/QuakeNeko/events/` |
| 自動事件（QuakeML） | `文件/QuakeNeko/events/auto/` |
| 紀錄檔 | macOS `~/Library/Logs/tw.exptech.quakeneko.desktop/`<br>Windows `%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/logs/` |
| 設定（`quakeneko.db`） | macOS `~/Library/Application Support/tw.exptech.quakeneko.desktop/`<br>Windows `%APPDATA%\tw.exptech.quakeneko.desktop\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/` |

紀錄檔每天或滿 10 MB 換一個新檔，保留 7 天、最多 30 個。「設定 → 一般」顯示事件與紀錄檔資料夾的位置，也能直接開啟紀錄檔資料夾。執行紀錄視窗的「記憶體」分頁列出目前與最高的記憶體用量，以及各用在哪裡。

## 開發

QuakeNeko 以 Rust（`crates/`）、Tauri 2 與 React（`apps/desktop/`）寫成。需要 [mise](https://mise.jdx.dev/)，它會安裝 `mise.toml` 指定的 Rust 與 Bun；Linux 另需幾個系統套件。

```bash
mise install
cd apps/desktop
bun install
bun run tauri dev
```

建置環境、測試、環境變數與發佈流程見 [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)，其他文件的索引在 [docs/README.md](docs/README.md)（皆為英文）。

## 授權

本專案以 [GNU Affero General Public License v3.0（AGPL-3.0-only）](LICENSE) 釋出。速度模型、走時表與字型的來源與授權見 [assets/README.md](assets/README.md)。
