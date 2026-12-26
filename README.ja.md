<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**リアルタイム地震波形表示・スペクトログラム解析・自動検測・震源決定・CMT モーメントテンソル解析を行うクロスプラットフォームデスクトップアプリ。**

[繁體中文](README.md) • [English](README.en.md) • **日本語** • [한국어](README.ko.md)

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=%E6%9C%80%E6%96%B0%E7%89%88&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[ダウンロード・更新履歴](https://github.com/ExpTechTW/QuakeNeko/releases) • [アーキテクチャ](docs/ARCHITECTURE.md) • [設計ドキュメント](docs/DESIGN.md) • [Commit 規約](commit.md)

</div>

---

## QuakeNeko とは

**QuakeNeko** は [ExpTech Studio](https://exptech.dev/) が開発するオープンソースの地震解析デスクトップソフトウェアです。**Rust + Tauri 2 + React + WebGL2** で構築されています。

フィルタ処理・FFT・ニューラルネット位相検測・3 次元走時震源決定・マグニチュード算出・CMT 解析といった重い計算はすべてネイティブ Rust エンジン（`qn-engine`）側で実行し、フロントエンドは 60 FPS の GPU 描画と軽快な操作性に専念しています。

---

## 主な機能

| 分野 | 内容 |
| :--- | :--- |
| **3 つの独立ウィンドウモード** | **リアルタイムモード**（SeedLink ストリーミング＋バックグラウンド自動監視）、**ファイルモード**（オフライン波形ファイル解析）、**履歴モード**（日時指定で FDSN サーバーから過去波形を取得・解析）を同時に利用可能 |
| **多様な波形フォーマット対応** | MiniSEED 2/3、SAC Binary / Alpha、SEG-Y / SU、ObsPy SLIST / TSPAIR、CWA / GDMS / TSMIP TXT、汎用 CSV / TSV |
| **60 FPS WebGL2 描画** | **波形 (`W`) / スペクトル (`S`) / スペクトログラム (`G`) / 粒子運動 (`O`)** を単一・選択・全チャンネル単位で切替可能、全成分／上下動 Z のワンクリック切替、ゼロ位相 Butterworth フィルタ |
| **カラーマップ＆dB 範囲調整** | 7 種類の配色（Inferno、**Swarm クラシック Jet**、Viridis、Magma、Plasma、Turbo、グレースケール）と GPU リアルタイム dB 上下限調整（自動／手動スライダー＆数値入力） |
| **自動監視・震源決定** | 深層学習 (ONNX) 自動検測＋STA/LTA トリガーにより 5 分窓を 30 秒周期で自動解析・更新。台湾 3-D `TW-PS-H14` / 1-D 速度構造モデル、`gdms-eq` 到達円、インタラクティブ地図、連続記録図（ヘリコーダー）に対応 |
| **`gdms-eq` 全マグニチュード＆CMT** | **ML**（Shin 1993）、**ML\***（Guan 2020）、**Mw**（Brune ω² S 波スペクトル）、**Mw\***（台湾地域グリーン関数同梱による CMT 解析＋SVG 発震機構解ビーチボール）、**Mpd**（P 波初期変位）、**Md**（継続時間マグニチュード）、**Mj**（気象庁変位マグニチュード、坪井 1954）、IASPEI（2013）遠地マグニチュード **mb**、**mB_BB**、**Ms_20**、**Ms_BB** |
| **詳細な XML 出力** | 自動イベントを初報・改訂報・最終報・取消報と `<qn:cmt>` 情報を含む QuakeML / XML で自動保存 |
| **ログローテーション＆OTA 更新** | 毎日または 10 MB ごとの自動ログローテーション（14 日／最大 30 ファイル保持、panic・フロントエンドエラー記録）、NTP 時刻同期、5 言語 UI（繁中 / 簡中 / 英語 / 日本語 / 韓国語）、署名検証付きバックグラウンド OTA 更新 |

---

## ダウンロードとインストール

[GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases) から各 OS 向けインストーラーを入手できます：

| OS | アーキテクチャ | インストーラー |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon (`aarch64`) / Intel (`x86_64`) | `.dmg` |
| **Windows** | `x64` / `ARM64` | `.exe`（NSIS） |
| **Linux** | `x64` / `ARM64` | `.deb` |

> [!TIP]
> 内蔵の **OTA 自動更新** により、新バージョンはバックグラウンドで自動ダウンロード・署名検証され、次回起動時またはヘッダー／「設定 → 情報と更新」ボタンから即座に適用できます。

---

## 主なショートカットキー

| キー | 動作 |
| :--- | :--- |
| `⌘G` / `Ctrl+G` | 指定時刻へ移動 |
| `⌘S` / `Ctrl+S` | 現在のイベントを保存 |
| `⌘N` / `Ctrl+N` | 新規イベント作成 |
| `⌘Z` / `⇧⌘Z` | 元に戻す / やり直し |
| `⌘,` / `Ctrl+,` | 設定を開く |
| `?` | ショートカット一覧を表示 |
| `←` / `→`、`=` / `-` | 波形のスクロール / 拡大縮小 |
| `End` | リアルタイム表示へ戻る |
| `W` / `.` / `G` / `O` | 波形 / スペクトル / スペクトログラム / 粒子運動を切替 |
| `F` | フィルタのオン／オフ |
| `P` / `S` | P 波 / S 波の検測 |
| `C` / `D` / `N`、`0`–`4` | 初動極性 / 検測重みの設定 |

---

## データ・ログ保存先

- **イベント・自動監視 XML**：`Documents/QuakeNeko/events/`（自動監視は `events/auto/`、環境変数 `QN_EVENTS_DIR` で変更可能）
- **ログフォルダ**（左パネル「ログ」タブまたは「設定 → 一般」からワンクリックで開けます。環境変数 `QN_LOG_DIR` で変更可能）：
  - macOS：`~/Library/Logs/tw.exptech.quakeneko.desktop/`
  - Windows：`%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`
  - Linux：`$XDG_DATA_HOME/tw.exptech.quakeneko.desktop/logs/`
- **CMT グリーン関数ストア**：アプリリソースに同梱（環境変数 `QN_GF_STORE` で独自 `GFS1`／`GFS2` ファイルを指定可能）

---

## 開発とビルド

### 必要環境
- **Rust** `1.95+`（Edition 2024）
- **Bun** `1.2+`
- Linux 環境では WebKitGTK / GTK3 開発パッケージが必要です（[.github/workflows/ci.yml](.github/workflows/ci.yml) を参照）

### 実行コマンド

```bash
# デスクトップ開発モードを起動
cd apps/desktop
bun install
bun run tauri dev

# フロントエンド検証（Lint / 型チェック / テスト / ビルド）
bun run lint
bun run typecheck
bun run test
bun run build

# Rust ワークスペース検証（リポジトリルート）
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## リポジトリ構成

```text
QuakeNeko/
├── apps/desktop/        # Tauri 2 デスクトップシェル（src-tauri）と React + WebGL2 UI（src）
├── assets/              # 自動検測 ONNX モデル、台湾速度構造モデル、地域グリーン関数（GFS2）
├── crates/
│   ├── qn-core/         # 共通地震学データ型（Trace, Pick, Event, CMT, 球面幾何）
│   ├── qn-dsp/          # 信号処理（Butterworth, FFT, 計器特性除去, Wood-Anderson）
│   ├── qn-mseed/        # MiniSEED 2/3 パーサー
│   ├── qn-net/          # SeedLink、FDSN（StationXML / Dataselect / Event）、SNTP
│   ├── qn-picker/       # 深層学習 (ONNX) 自動検測器
│   ├── qn-velocity/     # 1 次元・3 次元（TW-PS-H14）走時計算エンジン
│   ├── qn-locate/       # グリッド関連付け・HYPO71 / Geiger 震源決定
│   ├── qn-magnitude/    # ML, ML*, Mw, CMT Mw*, Mpd, Md, Mj, mb, mB_BB, Ms_20, Ms_BB 計算
│   ├── qn-pipeline/     # バッチ＆リアルタイム監視パイプライン、QuakeML / XML 出力
│   └── qn-engine/       # 非同期エンジン、波形キャッシュ、多形式入出力、バイナリフレーム
└── docs/                # アーキテクチャ・設計ドキュメント
```

---

## ライセンス

本プロジェクトは **[GNU Affero General Public License v3.0 (AGPL-3.0-only)](LICENSE)** の下で公開されています。
