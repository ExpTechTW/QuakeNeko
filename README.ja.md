<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**地震波形をリアルタイムで表示し、検測、震源決定、マグニチュードと震度の計算を行うデスクトップソフトウェア。macOS、Windows、Linux に対応。**

[繁體中文](README.md) • [English](README.en.md) • **日本語** • [한국어](README.ko.md)

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=%E6%9C%80%E6%96%B0%E7%89%88&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[ダウンロード・更新履歴](https://github.com/ExpTechTW/QuakeNeko/releases) • [ドキュメント](docs/README.md) • [Commit 規約](commit.md)

</div>

---

QuakeNeko は [ExpTech Studio](https://exptech.dev/) が開発するオープンソースの地震解析ソフトウェアです。観測点のデータをリアルタイムで受信し、地震を自動で見つけて通知します。過去の波形の取得や手元のファイルの読み込みもでき、検測、震源決定、マグニチュードと震度の計算を自分で行えます。画面の言語は繁体字中国語、簡体字中国語、英語、日本語、韓国語です。

![レビューデスク：地図、波形、検測、震源決定、マグニチュード](.github/assets/screenshots/review.ja.webp)

## ダウンロードとインストール

[GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases) から入手できます。

| OS | アーキテクチャ | インストーラー |
| :--- | :--- | :--- |
| macOS | Apple Silicon、Intel | `.dmg` |
| Windows | x64、ARM64 | `.exe` |
| Linux（Debian、Ubuntu 系） | x64、ARM64 | `.deb` |

バージョンは 2 種類あります。`26w50a` のような名前は**スナップショット版**（プレリリース）で、新機能や修正があるたびに公開されます。`v26.1` のような名前は**正式版**です。どちらも同じ種類のバージョンにだけ更新されます。

更新は 10 分ごとに確認し、バックグラウンドでダウンロードして署名を検証します。上部バーまたは「設定 → バージョン・更新」の「再起動して更新」を押すとすぐに、押さなければ次回の起動時にインストールされます。

## 使い始める

1. 起動すると、内蔵の 2 つのデータソース（EarthScope と ExpTech Studio）に接続し、台湾の観測点の直近 10 分間の波形を表示して、自動監視を始めます。
2. 上部バーの「レビューデスクを開く」で別のウィンドウを開きます。左側の「データ」で観測点と時刻を選んで過去の波形を取得するか、波形ファイルをウィンドウにドロップします。
3. 「自動ピック」を押すか、到達時刻にポインタを合わせて `P` または `S` を押します。3 観測点以上、4 個以上のピックがあれば震源を決定できます。最後の変更から 5 秒後に震源決定とマグニチュードの計算が自動で行われます。
4. `⌘S`（`Ctrl+S`）で保存します。保存していない内容があるときは、レビューデスクを閉じる前やアプリを終了する前に確認します。

## 2 種類のウィンドウ

| ウィンドウ | 用途 |
| :--- | :--- |
| **リアルタイムウィンドウ** | リアルタイム波形、自動監視、地震アラート。ピックとイベントは閲覧のみで、編集はできません |
| **レビューデスク**（複数開けます） | 過去の波形やファイルを読み込み、検測、震源決定、マグニチュード計算、保存を行います。リアルタイム監視には影響しません |

アラートや自動イベントの「レビュー」を押すと、そのイベントをレビューデスクで開いて波形を取得します。カタログ地震では波形だけを取得するので、ピックと震源決定は自分で行います。ヘリコーダ、チャンネルごとの震度解析、実行ログはそれぞれ専用のウィンドウで開きます。

![リアルタイムウィンドウ：地図、波形、自動検知した地震](.github/assets/screenshots/live.ja.webp)

## 機能

### データソース

| 種類 | 対応 |
| :--- | :--- |
| リアルタイム | SeedLink（サーバーが対応していれば 4.0、それ以外は 3.x）、FDSN、Winston Wave Server、Earthworm WaveServerV。複数のソースに同時に接続できます |
| 過去のデータ | FDSN、Winston、Earthworm のソースから取得（1 回に最大 6 時間）。データのない観測点は、有効になっている他の FDSN ソースに問い合わせます |
| 地震カタログ | USGS の台湾周辺、過去 7 日間、M 3.0 以上の地震。5 分ごとに更新 |
| 波形ファイル | MiniSEED 2/3、SAC（バイナリ・テキスト）、SEG-Y、Seismic Unix、ObsPy SLIST / TSPAIR、気象庁（JMA）強震 CSV、防災科研 K-NET / KiK-net CSV、CWA / GDMS / TSMIP テキスト、一般的な CSV / TSV / 数値テキスト |
| 計器応答 | SEED RESP、SeisComP XML、StationXML。FDSN ソースの応答は自動でダウンロードします |

### 波形

- 行ごとに波形、スペクトル、スペクトログラム、粒子軌跡を切り替えられます。全行の一括切り替えもできます。
- 波形上をドラッグして囲むと拡大します。`Backspace` で前の時間範囲に戻ります。
- Butterworth フィルタ（帯域通過、高域通過、低域通過、1〜20 次）。過去のデータとファイルには、位相遅れのない双方向フィルタも使えます。
- スペクトログラムの配色は Swarm のクラシック配色を含む 7 種類。dB 範囲は自動または手動で、チャンネルごとにも設定できます。
- ヘリコーダ：1 チャンネルの数時間分の波形を複数行で表示します。ダブルクリックすると、その時間帯をレビューデスクで開きます。

![各観測点のスペクトログラム表示](.github/assets/screenshots/spectrogram.ja.webp)

### 検測と震源決定

- 自動ピックにはニューラルネットワーク PhaseNet を使います。震央から 1000 km 以上離れた観測点では、予測した P 波の時刻の付近を探します。
- 震源決定は HYPO71 方式の反復最小二乗法で行い、誤差、方位角ギャップ、A〜D の品質を示します。
- 速度モデルと走時表：台湾（1 次元と 3 次元の TW-PS-H14）、日本（JMA2001、JMA2020）、米国、イタリア、インド、および全球の IASP91 と AK135。
- 「全球観測点を追加」は、遠い地震に全球の広帯域観測点を最大 30 点加え、震源を決め直して遠地マグニチュードを計算します。

### マグニチュード

| 分類 | マグニチュード |
| :--- | :--- |
| ローカル | ML（Shin 1993）、ML\*（Guan 2020）、Md（コーダ継続時間）、Mj（気象庁、坪井 1954） |
| P 波初動部の変位 | Mpd |
| モーメント | Mw（S 波スペクトル）、Mw\*（台湾の地域モーメントテンソル解析）、Mww（W フェーズ、発震機構解つき） |
| 遠地 | mb、mB_BB、Ms_20、Ms_BB（IASPEI 2013）、Mwp、Mwpd |

飽和したマグニチュードには `≥` が付き、実際の値はさらに大きい可能性があります。不正確な可能性がある値には理由を表示します。ML と ML\* は台湾のデータ、Mj は日本のデータで較正され、Mw\* は台湾の地殻で計算しているため、他の地域では参考値となり、画面にその旨を表示します。計算方法と限界は [docs/SEISMOLOGY.md](docs/SEISMOLOGY.md) にあります。

### 震度

- 地図の「震度」モードは、表示中の時間範囲（最長 30 分）における各観測点の震度を示します。
- 階級：台湾 CWA 2020 と 2020 年以前の旧基準、気象庁震度と長周期地震動階級、米国 USGS MMI、中国 CSIS 烈度。
- チャンネルごとの「地震動・震度解析」では、PGA、PGV、フーリエスペクトル、応答スペクトル、H/V スペクトル比も確認できます。

![チャンネルごとの地震動・震度解析](.github/assets/screenshots/analysis.ja.webp)

### 津波シミュレーション

- 上部バーから空白のタブを開いて入力するか、イベントのメニューの「津波シミュレーション…」でその地震の震源とメカニズムを取り込みます。位置とモーメントマグニチュードがあれば計算でき、残りはプログラムが推定します。
- 8 種類のモデル：TUNAMI-N2、TUNAMI-F1（日本）、JAGURS（日本・オーストラリア）、COMCOT（米国コーネル大学・ニュージーランド）、MOST、GeoClaw（米国）、Tsunami-HySEA（スペイン）、easyWave（ドイツ）。震央の地域に応じて 1 つを推奨します。いずれも公開論文に基づいて新たに書いたもので、各機関のプログラムではありません。
- 海底地形は GEBCO 2026 です。計算中は進捗と残り時間を表示します。結果には最大波高、到達時刻、波のアニメーション、流速、沿岸の区域、検潮所の波形があります。
- 共有画像にはすべてのパラメータとその出所を載せ、未入力の項目を明示します。
- これはシミュレーションであり、津波警報ではありません。防災には公式の発表に従ってください。

![津波シミュレーション：最大波高と沿岸の区域](.github/assets/screenshots/tsunami.ja.webp)

### 自動監視と通知

- 既定では 30 秒ごとに直近 5 分間のデータを解析し、複数の観測点が同時に揺れたときは早めに解析します。イベントは新しいデータで更新され、最後に確定または取消になります。
- 新しい地震の震源が決まると、音を鳴らしてウィンドウを前面に出します。設定した規模（既定 3.0）以上では、システム通知とウィンドウ内のアラートも表示します。
- Discord の webhook に最大 5 件まで投稿できます。規模のしきい値は webhook ごとに設定でき、震源レポートの画像が付きます。投稿は常に繁体字中国語です。
- ウィンドウを閉じてもシステムトレイで監視を続けます。設定でオフにできます。

### 共有とバックアップ

- 震源レポート、震度分布図、震度解析は PNG で保存またはクリップボードにコピーできます。前の 2 つは 1920×1080 で、文字は常に繁体字中国語です。
- イベントは QuakeML 1.2、HYPO71、JSON で書き出せます。
- 「設定 → バックアップ」で設定を 1 つのファイルに書き出し、別のコンピューターで読み込めます。Discord の webhook URL はファイルに含まれません。

## キーボードショートカット

macOS では `⌘`、Windows と Linux では `Ctrl` を使います。`?` を押すと全一覧が開き、変更もできます。

| キー | 動作 | ウィンドウ |
| :--- | :--- | :--- |
| `⌘G` | 指定した時刻へ移動 | 両方 |
| `⌘S` | 現在のイベントを保存 | 両方 |
| `⌘,` | 設定 | 両方 |
| `←` `→` / `=` `-` | 波形の移動 / 拡大・縮小 | 両方 |
| `W` `.` `G` `O` | 波形、スペクトル、スペクトログラム、粒子軌跡 | 両方 |
| `F` | フィルタのオン・オフ | 両方 |
| `End` | リアルタイムに戻る | リアルタイム |
| `P` `S` | ポインタの位置に P 波、S 波を記録 | レビューデスク |
| `C` `D` `N` | 初動の上、下、不明 | レビューデスク |
| `0`–`4` | ピックの重み（0 が最良） | レビューデスク |
| `⌘N` | 新しいイベント | レビューデスク |
| `⌘Z` / `⇧⌘Z` | 元に戻す / やり直す | レビューデスク |

## ファイルの保存場所

| 内容 | 場所 |
| :--- | :--- |
| 保存したイベント（JSON） | `書類（Documents）/QuakeNeko/events/` |
| 自動イベント（QuakeML） | `書類（Documents）/QuakeNeko/events/auto/` |
| ログ | macOS `~/Library/Logs/tw.exptech.quakeneko.desktop/`<br>Windows `%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/logs/` |
| 設定（`quakeneko.db`） | macOS `~/Library/Application Support/tw.exptech.quakeneko.desktop/`<br>Windows `%APPDATA%\tw.exptech.quakeneko.desktop\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/` |

ログは毎日、または 10 MB ごとに新しいファイルになり、7 日間、最大 30 ファイルを保持します。「設定 → 一般」でイベントとログのフォルダの場所を確認でき、ログフォルダを開けます。実行ログのウィンドウの「メモリ」タブには、現在と最大のメモリ使用量とその内訳が表示されます。

## 開発

QuakeNeko は Rust（`crates/`）、Tauri 2 と React（`apps/desktop/`）で書かれています。[mise](https://mise.jdx.dev/) が必要で、`mise.toml` に書かれたバージョンの Rust と Bun がインストールされます。Linux ではシステムパッケージも必要です。

```bash
mise install
cd apps/desktop
bun install
bun run tauri dev
```

環境の準備、テスト、環境変数、リリースについては [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)、その他のドキュメントは [docs/README.md](docs/README.md) を参照してください（いずれも英語）。

## ライセンス

[GNU Affero General Public License v3.0（AGPL-3.0-only）](LICENSE) の下で公開しています。速度モデル、走時表、フォントの出典とライセンスは [assets/README.md](assets/README.md) にあります。
