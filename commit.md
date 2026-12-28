# Commit 格式

**一個 commit 只處理一件可以獨立說明、驗證與回退的事。** QuakeNeko 包含 Rust 地震分析核心（`crates/`）與 Tauri 2 + React 桌面介面（`apps/desktop/`）；提交前不只要確認能建置，也要確認測試與實際行為正確。

> 訊息格式由 `tool/check/commits.sh` 機械強制執行 —— 那支腳本才是規格，本文件是它的說明。`.githooks/commit-msg` 在寫訊息時就擋（rebase、merge、cherry-pick、revert 進行中不檢查），`.githooks/pre-push` 在推之前再走一次整個 range，CI 的 `gates` job 是最後一道。啟用 hook：
>
> ```sh
> git config core.hooksPath .githooks
> ```

---

## 訊息格式

```text
<type>(<scope>): <英文摘要>

Platform: <desktop|macos|windows|linux|all>

<Category>(zh-Hant): <繁體中文更新日誌條目>
<Category>(en-US): <英文更新日誌條目>
```

有更新日誌條目就一定要有 `Platform:`（見「平台 trailer」）。

範例：

```text
fix(wave): apply display filter to spectrogram and XY rows

Platform: desktop

Fix(zh-Hant): 切換濾波器時頻譜圖、頻譜與質點運動畫面會即時更新，20 Hz 測站不再誤拒 1–10 Hz 帶通
Fix(en-US): display filters now update spectrogram, spectra, and particle-motion rows and no longer reject 1-10 Hz bandpass on 20 Hz channels
```

純內部變更不需要寫更新日誌條目：

```text
test(engine): pin monitor backfill recovery behavior
docs: define the commit and release workflow
ci: add desktop build matrix and snapshot release pipeline
```

---

## 摘要行

```text
fix(monitor): recover from transient FDSN backfill errors
└┬┘ └──┬───┘  └────────────────────┬────────────────────┘
 type  scope                      摘要
```

### type

| type | 用在 | 需要使用者更新日誌條目 |
|---|---|---|
| `feat` | 新增使用者可用的功能 | 是，使用 `New` |
| `fix` | 修正使用者遇得到的錯誤 | 是，使用 `Fix` |
| `perf` | 行為不變但更快或更省資源 | 是，使用 `Optimization` |
| `refactor` | 對外行為不變的結構調整 | 否 |
| `docs` | 只有文件 | 否 |
| `test` | 只有測試或測試工具 | 否 |
| `build` | 建置、相依套件、打包或版本 | 否；若改變使用者行為則例外 |
| `ci` | GitHub Actions 或檢查流程 | 否 |
| `style` | 只有格式，沒有語意或視覺變化 | 否 |
| `chore` | 其他維護工作 | 否 |
| `revert` | 回退既有 commit | 視被回退的使用者影響決定 |

### scope

scope 選填，只能用小寫英文字母、數字與 `.`、`_`、`-`。腳本不限定名稱，常用範圍：

- 波形與視覺化：`wave`、`spectro`、`helicorder`、`xy`、`map`、`analysis`、`report`
- 地震分析與自動化：`picker`、`locate`、`magnitude`、`intensity`、`velocity`、`monitor`、`event`、`catalog`、`qc`
- 介面與系統：`desktop`、`ui`、`shell`、`settings`、`i18n`、`notify`、`updater`
- 資料與來源：`mseed`、`net`、`sources`、`stations`、`history`、`store`
- 基礎設施：`core`、`engine`、`dsp`、`pipeline`、`e2e`、`release`

### 英文摘要

- 使用英文與純 ASCII。
- 使用祈使句：`add`、`fix`、`keep`、`stop`、`show`。
- 最多 72 個字元，結尾不加句號。

---

## 使用者更新日誌條目

分類只有三種：

| 分類 | 用途 |
|---|---|
| `New` | 新功能 |
| `Optimization` | 效能或體驗最佳化 |
| `Fix` | 錯誤修正 |

使用者可見的 commit（`feat`、`fix`、`perf`）至少要有一組 `zh-Hant` 與 `en-US`，且兩個語言在每個分類的條目數必須一致。另外可以加上 `zh-Hans`、`zh-Hant-HK`、`ja-JP`、`ko-KR`，寫了的分類條目數也要與 `zh-Hant` 相同；其他語言代碼會被擋下。

`tool/release/notes.sh` 會原文提取這些條目組成 GitHub Release 更新日誌，`tool/release/discord.py` 會將繁體中文部分發佈到 Discord。條目請寫使用者讀得懂的結果，而非內部實作細節。

---

## 平台 trailer

有更新日誌條目的 commit 一定要寫 `Platform:`，放在條目前：

- `desktop`（或 `all`）：影響所有桌面版（Windows、macOS、Linux）。
- `macos`、`windows`、`linux`：只影響單一桌面作業系統。

| trailer | 標記 |
|---|---|
| `desktop` / `all` | ![Windows](.github/assets/windows.svg) ![macOS](.github/assets/macos.svg) ![Linux](.github/assets/linux.svg) |
| `windows` / `macos` / `linux` | ![Windows](.github/assets/windows.svg) / ![macOS](.github/assets/macos.svg) / ![Linux](.github/assets/linux.svg) |

---

## 版本與 release

**版本不用手改。** `tool/release/version.sh` 從 git 狀態推導所有版本值，`--write` 會自動寫入：
- `Cargo.toml`（`[workspace.package]`，所有 crate 包含 `apps/desktop/src-tauri` 皆透過 `version.workspace = true` 繼承）
- `apps/desktop/package.json`
- `apps/desktop/src-tauri/tauri.conf.json`

版本命名沿用 TREM-Lite（Minecraft 式），由 `26w50a` 開始：

| 值 | 意義 | 發布版 | 快照版 |
|---|---|---|---|
| `label` | 人看的名字 | `26.1` | `26w50a` |
| `train` | 這個快照在往哪個發布版走 | `26.1` | `26.1` |
| `semver` | Tauri / Cargo 比對用的語意化版本 | `26.1.0` | `26.1.0-26w50a` |
| `code` | 單調遞增的建置序號 | `126000070` | `126000071` |

- 發布版 tag 為 `v<yy>.<n>`（例：`v26.1`、`v26.1.1`），由人手動推 tag，Release workflow 會建立 draft release 待人工確認後發佈。
- 快照 tag 為裸的 `<yy>w<week><letter>`（例：`26w50a`），推上 `main` 且上一個已發佈的快照之後有更新日誌條目時，自動建置並發佈為 pre-release；手動執行 Release workflow 時，沒有更新日誌條目也會發佈，但已發佈過快照的 commit 會略過。
- 週次以 **Asia/Taipei** 時區的 ISO 週計算。

```sh
tool/release/version.sh           # 印出 QN_LABEL / QN_TRAIN / QN_SEMVER / QN_CODE / QN_DATE
tool/release/version.sh --json
tool/release/version.sh --write   # 寫入 Cargo.toml / package.json / tauri.conf.json
```

---

## 驗證

本地與 CI 共用同一支檢查腳本 `tool/check/ci.sh`（`.githooks/pre-push` 會在推之前自動執行）：

```sh
tool/check/ci.sh           # 完整 CI 檢查（前端 lint/typecheck/test/build + Rust fmt/clippy/test）
tool/check/ci.sh --fast    # 同上，但略過 Rust 測試
```

`QN_PREPUSH_FAST=1 git push` 讓 pre-push 改跑 `--fast`。

CI 另外要求 PR 分支已 rebase 到目標分支且沒有 merge commit，用 actionlint 檢查 workflow，並編譯六個桌面目標（macOS、Linux、Windows 各有 x86_64 與 aarch64）。

如需分開執行：

### Rust

```sh
tool/check/ci.sh --rust-fmt
tool/check/ci.sh --rust-clippy
tool/check/ci.sh --rust-test
```

### Desktop 前端

```sh
tool/check/ci.sh --frontend
```

---

## 禁止

- `Co-Authored-By:` / `Signed-off-by:` 中出現工具、agent 或模型名稱（claude、copilot、cursor、gpt、codex、gemini、`[bot]`…）。
- `Generated with`、機器人 emoji、`claude.com` 或 `openai.com` 連結等宣傳文字。
- `fix: update`、`feat: stuff` 等無法判斷行為的摘要。
