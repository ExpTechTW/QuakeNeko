<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**지진 파형을 실시간으로 보고, 도달 시각을 피킹하고, 진원을 결정하고, 규모와 진도를 계산하는 데스크톱 프로그램. macOS, Windows, Linux 지원.**

[繁體中文](README.md) • [English](README.en.md) • [日本語](README.ja.md) • **한국어**

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=%EC%B5%9C%EC%8B%A0%20%EB%B2%84%EC%A0%84&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[다운로드 및 변경 내역](https://github.com/ExpTechTW/QuakeNeko/releases) • [문서](docs/README.md) • [Commit 가이드](commit.md)

</div>

---

QuakeNeko는 [ExpTech Studio](https://exptech.dev/)가 개발하는 오픈소스 지진 분석 프로그램입니다. 관측소의 실시간 데이터를 받아 지진을 자동으로 찾아 알려 줍니다. 과거 파형을 가져오거나 가지고 있는 파일을 열어 직접 피킹하고, 진원을 결정하고, 규모와 진도를 계산할 수도 있습니다. 화면 언어는 번체 중국어, 간체 중국어, 영어, 일본어, 한국어입니다.

![검토 창: 지도, 파형, 피킹, 진원 결정, 규모](.github/assets/screenshots/review.ko.webp)

## 다운로드 및 설치

[GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases)에서 설치 파일을 받으세요.

| 운영체제 | 아키텍처 | 설치 파일 |
| :--- | :--- | :--- |
| macOS | Apple Silicon, Intel | `.dmg` |
| Windows | x64, ARM64 | `.exe` |
| Linux(Debian, Ubuntu 계열) | x64, ARM64 | `.deb` |

버전은 두 종류입니다. `26w50a` 같은 이름은 **스냅샷**(시험판)으로, 새 기능이나 수정이 있을 때마다 배포됩니다. `v26.1` 같은 이름은 **정식 버전**입니다. 각 종류는 같은 종류의 버전으로만 업데이트됩니다.

프로그램은 10분마다 업데이트를 확인하고, 백그라운드에서 내려받아 서명을 검증합니다. 상단 표시줄이나 "설정 → 정보 및 업데이트"의 "다시 시작하여 업데이트"를 누르면 바로 설치되고, 누르지 않으면 다음에 시작할 때 설치됩니다.

## 시작하기

1. 프로그램을 시작하면 기본 제공되는 두 데이터 소스(EarthScope와 ExpTech Studio)에 연결하고, 대만 관측소의 최근 10분 파형을 표시하며, 자동 감시를 시작합니다.
2. 상단 표시줄의 "검토 창 열기"를 눌러 다른 창을 엽니다. 왼쪽 "데이터"에서 관측소와 시각을 골라 과거 파형을 가져오거나, 파형 파일을 창에 끌어다 놓습니다.
3. "자동 피킹"을 누르거나, 도달 시각에 포인터를 두고 `P` 또는 `S`를 누릅니다. 관측소 3곳 이상에서 피킹이 4개 이상 있으면 진원을 결정할 수 있습니다. 마지막 변경 후 5초가 지나면 진원 결정과 규모 계산이 자동으로 실행됩니다.
4. `⌘S`(`Ctrl+S`)로 저장합니다. 저장하지 않은 내용이 있으면 검토 창을 닫거나 앱을 종료하기 전에 확인합니다.

## 두 종류의 창

| 창 | 용도 |
| :--- | :--- |
| **실시간 창** | 실시간 파형, 자동 감시, 지진 알림. 피킹과 이벤트는 보기만 할 수 있고 편집할 수 없습니다 |
| **검토 창**(여러 개 열 수 있음) | 과거 파형이나 파일을 불러와 피킹, 진원 결정, 규모 계산, 저장을 합니다. 실시간 감시에는 영향을 주지 않습니다 |

알림이나 자동 이벤트에서 "검토"를 누르면 그 이벤트를 검토 창에서 열고 파형을 가져옵니다. 목록의 지진은 파형만 가져오므로 피킹과 진원 결정은 직접 해야 합니다. 헬리코더, 채널별 진도 분석, 실행 로그는 각각 별도의 창에서 열립니다.

![실시간 창: 지도, 파형, 자동으로 감지한 지진](.github/assets/screenshots/live.ko.webp)

## 기능

### 데이터 소스

| 종류 | 지원 |
| :--- | :--- |
| 실시간 데이터 | SeedLink(서버가 지원하면 4.0, 아니면 3.x), FDSN, Winston Wave Server, Earthworm WaveServerV. 여러 소스에 동시에 연결할 수 있습니다 |
| 과거 데이터 | FDSN, Winston, Earthworm 소스에서 한 번에 최대 6시간까지 가져옵니다. 데이터가 없는 관측소는 사용 중인 다른 FDSN 소스에 다시 요청합니다 |
| 지진 목록 | USGS의 최근 7일간 대만 지역 M 3.0 이상 지진. 5분마다 갱신 |
| 파형 파일 | MiniSEED 2/3, SAC(이진 및 텍스트), SEG-Y, Seismic Unix, ObsPy SLIST / TSPAIR, 일본 기상청(JMA) 강진 CSV, NIED K-NET / KiK-net CSV, CWA / GDMS / TSMIP 텍스트, 일반 CSV / TSV / 숫자 텍스트 |
| 기기 응답 | SEED RESP, SeisComP XML, StationXML. FDSN 소스의 응답은 자동으로 내려받습니다 |

### 파형

- 행마다 파형, 스펙트럼, 스펙트로그램, 입자 운동을 바꿔 볼 수 있고, 모든 행을 한 번에 바꿀 수도 있습니다.
- 파형 위에서 끌어 영역을 지정하면 확대됩니다. `Backspace`로 이전 시간 범위로 돌아갑니다.
- Butterworth 대역 통과, 고역 통과, 저역 통과 필터(1~20차). 과거 데이터와 파일에는 위상 지연이 없는 양방향 필터도 쓸 수 있습니다.
- 스펙트로그램 색상표는 Swarm의 고전 색상표를 포함해 7종입니다. dB 범위는 자동 또는 수동이며 채널별로도 설정할 수 있습니다.
- 헬리코더: 한 채널의 몇 시간 분량 파형을 여러 줄로 표시합니다. 두 번 클릭하면 그 시간대를 검토 창에서 엽니다.

![관측소별 스펙트로그램 표시](.github/assets/screenshots/spectrogram.ko.webp)

### 피킹과 진원 결정

- 자동 피킹은 PhaseNet 신경망을 사용합니다. 진앙에서 1000 km 이상 떨어진 관측소에서는 예측한 P파 시각 주변을 찾습니다.
- 진원 결정은 HYPO71 방식의 반복 최소제곱법으로 하며, 오차, 방위각 공백, A~D 품질을 표시합니다.
- 속도 모델과 주시표: 대만(1D와 3D TW-PS-H14), 일본(JMA2001, JMA2020), 미국, 이탈리아, 인도, 그리고 전 지구용 IASP91과 AK135.
- "전 지구 관측소 추가"는 먼 지진에 전 지구 광대역 관측소를 최대 30곳 더하고, 진원을 다시 결정해 원거리 규모를 계산합니다.

### 규모

| 분류 | 규모 |
| :--- | :--- |
| 국지 규모 | ML(Shin 1993), ML\*(Guan 2020), Md(코다 지속 시간), Mj(일본 기상청, Tsuboi 1954) |
| P파 초기 변위 | Mpd |
| 모멘트 규모 | Mw(S파 스펙트럼), Mw\*(대만 지역 모멘트 텐서 역산), Mww(W 위상, 단층면해 포함) |
| 원거리 규모 | mb, mB_BB, Ms_20, Ms_BB(IASPEI 2013), Mwp, Mwpd |

포화된 규모에는 `≥`가 붙으며 실제 규모는 더 클 수 있습니다. 부정확할 수 있는 규모에는 이유를 표시합니다. ML과 ML\*는 대만, Mj는 일본 자료로 보정되었고 Mw\*는 대만 지각으로 계산되므로 다른 지역에서는 참고용이며, 화면에 그 사실을 표시합니다. 계산 방법과 한계는 [docs/SEISMOLOGY.md](docs/SEISMOLOGY.md)에 있습니다.

### 진도

- 지도의 "진도" 모드는 화면의 시간 범위(최대 30분)에서 각 관측소의 진도를 보여 줍니다.
- 등급: 대만 CWA 2020과 2020년 이전 기준, 일본 JMA 진도와 장주기 지진동 계급, 미국 USGS MMI, 중국 CSIS.
- 채널별 "지반운동 및 진도 분석"에서는 PGA, PGV, 푸리에 스펙트럼, 응답 스펙트럼, H/V 스펙트럼 비도 볼 수 있습니다.

![채널별 지반운동 및 진도 분석](.github/assets/screenshots/analysis.ko.webp)

### 지진해일 시뮬레이션

- 상단 바에서 빈 탭을 열어 직접 입력하거나, 이벤트 메뉴의 "지진해일 시뮬레이션…"으로 그 지진의 진원과 메커니즘을 가져옵니다. 위치와 모멘트 규모만 있으면 계산할 수 있고 나머지는 프로그램이 유도합니다.
- 모델 8가지: TUNAMI-N2, TUNAMI-F1(일본), JAGURS(일본·호주), COMCOT(미국 코넬 대학교·뉴질랜드), MOST, GeoClaw(미국), Tsunami-HySEA(스페인), easyWave(독일). 진앙 지역에 따라 하나를 추천합니다. 모두 공개 논문을 바탕으로 새로 작성한 것이며 각 기관의 프로그램이 아닙니다.
- 해저 지형은 GEBCO 2026입니다. 계산하는 동안 진행률과 남은 시간을 표시합니다. 결과에는 최대 파고, 도달 시각, 파동 애니메이션, 유속, 연안 구역, 검조소 파형이 있습니다.
- 공유 이미지에는 모든 매개변수와 출처가 실리며, 입력하지 않은 항목을 표시합니다.
- 이것은 시뮬레이션이며 지진해일 특보가 아닙니다. 방재에는 공식 발표를 따르십시오.

![지진해일 시뮬레이션: 최대 파고와 연안 구역](.github/assets/screenshots/tsunami.ko.webp)

### 자동 감시와 알림

- 기본값으로 30초마다 최근 5분의 데이터를 분석하고, 여러 관측소가 동시에 흔들리면 더 일찍 분석합니다. 이벤트는 새 데이터에 따라 갱신되다가 마지막에 확정되거나 철회됩니다.
- 새 지진의 진원이 결정되면 소리를 내고 창을 맨 앞으로 가져옵니다. 설정한 규모(기본 3.0) 이상이면 시스템 알림을 보내고 창 안에 지진 알림도 표시합니다.
- Discord webhook 최대 5개에 게시할 수 있습니다. webhook마다 규모 기준을 따로 정하며, 진원 보고서 이미지가 함께 올라갑니다. 게시물은 항상 번체 중국어입니다.
- 창을 닫아도 시스템 트레이에서 감시를 계속합니다. 설정에서 끌 수 있습니다.

### 공유와 백업

- 진원 보고서, 진도 분포도, 진도 분석을 PNG로 저장하거나 클립보드에 복사할 수 있습니다. 앞의 두 가지는 1920×1080이며 글자는 항상 번체 중국어입니다.
- 이벤트는 QuakeML 1.2, HYPO71, JSON으로 내보낼 수 있습니다.
- "설정 → 백업"은 설정을 파일 하나로 내보내며, 다른 컴퓨터에서 가져올 수 있습니다. Discord webhook URL은 파일에 들어가지 않습니다.

## 단축키

macOS에서는 `⌘`, Windows와 Linux에서는 `Ctrl`을 사용합니다. `?`를 누르면 전체 목록을 보고 바꿀 수 있습니다.

| 키 | 기능 | 창 |
| :--- | :--- | :--- |
| `⌘G` | 지정한 시각으로 이동 | 모두 |
| `⌘S` | 현재 이벤트 저장 | 모두 |
| `⌘,` | 설정 | 모두 |
| `←` `→` / `=` `-` | 파형 이동 / 확대·축소 | 모두 |
| `W` `.` `G` `O` | 파형, 스펙트럼, 스펙트로그램, 입자 운동 | 모두 |
| `F` | 필터 켜기·끄기 | 모두 |
| `End` | 실시간으로 돌아가기 | 실시간 창 |
| `P` `S` | 포인터 위치에 P파, S파 표시 | 검토 창 |
| `C` `D` `N` | 초동 위, 아래, 불명 | 검토 창 |
| `0`–`4` | 피킹 가중치(0이 가장 좋음) | 검토 창 |
| `⌘N` | 새 이벤트 | 검토 창 |
| `⌘Z` / `⇧⌘Z` | 실행 취소 / 다시 실행 | 검토 창 |

## 파일 위치

| 내용 | 위치 |
| :--- | :--- |
| 저장한 이벤트(JSON) | `문서(Documents)/QuakeNeko/events/` |
| 자동 이벤트(QuakeML) | `문서(Documents)/QuakeNeko/events/auto/` |
| 로그 | macOS `~/Library/Logs/tw.exptech.quakeneko.desktop/`<br>Windows `%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/logs/` |
| 설정(`quakeneko.db`) | macOS `~/Library/Application Support/tw.exptech.quakeneko.desktop/`<br>Windows `%APPDATA%\tw.exptech.quakeneko.desktop\`<br>Linux `~/.local/share/tw.exptech.quakeneko.desktop/` |

로그는 매일 또는 10 MB마다 새 파일로 바뀌며, 7일 동안 최대 30개를 보관합니다. "설정 → 일반"에서 이벤트와 로그 폴더의 위치를 확인하고 로그 폴더를 열 수 있습니다. 실행 로그 창의 "메모리" 탭에는 현재와 최고 메모리 사용량, 그리고 그 내역이 표시됩니다.

## 개발

QuakeNeko는 Rust(`crates/`), Tauri 2와 React(`apps/desktop/`)로 작성되었습니다. [mise](https://mise.jdx.dev/)가 필요하며, `mise.toml`에 지정된 버전의 Rust와 Bun을 설치해 줍니다. Linux에서는 시스템 패키지도 필요합니다.

```bash
mise install
cd apps/desktop
bun install
bun run tauri dev
```

환경 준비, 테스트, 환경 변수, 배포는 [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)에, 다른 문서의 목록은 [docs/README.md](docs/README.md)에 있습니다(모두 영어).

## 라이선스

[GNU Affero General Public License v3.0(AGPL-3.0-only)](LICENSE)로 배포됩니다. 속도 모델, 주시표, 글꼴의 출처와 라이선스는 [assets/README.md](assets/README.md)에 있습니다.
