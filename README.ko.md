<div align="center">

<img src=".github/assets/logo.svg" alt="QuakeNeko Logo" width="88" height="88" />

# QuakeNeko

**실시간 지진 파형 조회, 스펙트로그램 분석, 자동 위상 피킹, 진원 결정, CMT 모멘트 텐서 역산을 지원하는 크로스 플랫폼 데스크톱 애플리케이션.**

[繁體中文](README.md) • [English](README.en.md) • [日本語](README.ja.md) • **한국어**

[![Releases](https://img.shields.io/github/v/tag/ExpTechTW/QuakeNeko?sort=date&label=%EC%B5%9C%EC%8B%A0%20%EB%B2%84%EC%A0%84&color=orange)](https://github.com/ExpTechTW/QuakeNeko/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/ExpTechTW/QuakeNeko/ci.yml?branch=main&label=CI)](https://github.com/ExpTechTW/QuakeNeko/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)](LICENSE)

[다운로드 및 변경 내역](https://github.com/ExpTechTW/QuakeNeko/releases) • [시스템 아키텍처](docs/ARCHITECTURE.md) • [설계 문서](docs/DESIGN.md) • [Commit 가이드](commit.md)

</div>

---

## QuakeNeko 소개

**QuakeNeko**는 [ExpTech Studio](https://exptech.dev/)에서 개발한 오픈소스 지진 분석 데스크톱 소프트웨어로, **Rust + Tauri 2 + React + WebGL2**로 구축되었습니다.

필터링, FFT, 신경망 위상 피킹, 3D 주시 기반 진원 결정, 규모 계산, CMT(Centroid Moment Tensor) 역산 등 모든 연산은 네이티브 Rust 엔진(`qn-engine`)에서 실행되며, 프런트엔드는 60 FPS GPU 렌더링과 반응성 높은 상호작용에 집중합니다. 실시간 지진 감시, 이력 이벤트 분석, 오프라인 다중 형식 파형 분석에 적합합니다.

---

## 주요 기능

| 영역 | 설명 |
| :--- | :--- |
| **세 가지 독립 창 모드** | **실시간 모드**(SeedLink 스트리밍 + 백그라운드 자동 감시), **파일 모드**(오프라인 파형 파일 분석 전용 창), **이력 모드**(지정 구간의 FDSN 이력 파형 조회 및 분석)를 동시에 실행 가능 |
| **다중 형식 파형 가져오기** | MiniSEED 2/3, SAC Binary / Alpha, SEG-Y / SU, ObsPy SLIST / TSPAIR, CWA / GDMS / TSMIP TXT, 일반 CSV / TSV 지원 |
| **60 FPS WebGL2 시각화** | 개별 또는 전체 채널에 대해 **파형 (`W`) / 스펙트럼 (`S`) / 스펙트로그램 (`G`) / 입자 운동 (`O`)** 전환, 전체 채널 / 수직 Z 원클릭 전환, 영위상 Butterworth 필터 지원 |
| **스펙트로그램 색상표 및 dB 범위** | 7종 색상표(Inferno, **Swarm 클래식 Jet**, Viridis, Magma, Plasma, Turbo, 그레이스케일)와 실시간 GPU 자동/수동 dB 범위 슬라이더 및 수치 입력 |
| **자동 감시 및 진원 결정** | 딥러닝(ONNX) 자동 피커와 STA/LTA 트리거로 5분 창을 30초 주기로 스캔 및 갱신. 대만 3-D `TW-PS-H14` 및 1-D 속도 모델, `gdms-eq` 도달 원, 인터랙티브 지도, 헬리코더 지원 |
| **전체 `gdms-eq` 규모 및 CMT** | **ML**(Shin 1993), **ML\***(Guan 2020), **Mw**(Brune ω² S파 스펙트럼), **Mw\***(대만 지역 그린 함수 내장 CMT 역산 + SVG 단층면해 비치볼), **Mpd**(P파 초기 변위), **Md**(지속시간 규모), **Mj**(일본 기상청 변위 규모, Tsuboi 1954), IASPEI(2013) 원거리 규모 **mb**, **mB_BB**, **Ms_20**, **Ms_BB** |
| **상세 XML 보고서** | 자동 이벤트를 초보·수정·확정·철회 이력과 `<qn:cmt>` 모멘트 텐서를 포함한 QuakeML / XML로 자동 저장하며, 개별 삭제 및 폴더 열기 지원 |
| **로그 로테이션 및 OTA 업데이트** | 매일 또는 10 MB마다 자동 로그 로테이션(14일 / 최대 30개 파일 보관, panic 및 프런트엔드 오류 기록), NTP 시각 동기화, 5개 언어 UI(번체 중국어 / 간체 중국어 / 영어 / 일본어 / 한국어), 서명 검증 백그라운드 OTA 업데이트 |

---

## 다운로드 및 설치

[GitHub Releases](https://github.com/ExpTechTW/QuakeNeko/releases)에서 운영체제에 맞는 설치 파일을 다운로드하세요.

| 운영체제 | 아키텍처 | 설치 파일 |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon (`aarch64`) / Intel (`x86_64`) | `.dmg` |
| **Windows** | `x64` / `ARM64` | `.exe` (NSIS) |
| **Linux** | `x64` / `ARM64` | `.deb` |

> [!TIP]
> 내장 **OTA 자동 업데이트**가 백그라운드에서 새 버전을 자동 다운로드하고 서명을 검증합니다. 상단 표시줄이나 **설정 → 정보 및 업데이트**에서 즉시 재시작하여 적용하거나, 다음 실행 시 자동 설치할 수 있습니다.

---

## 주요 단축키

| 단축키 | 기능 |
| :--- | :--- |
| `⌘G` / `Ctrl+G` | 지정 시각으로 이동 |
| `⌘S` / `Ctrl+S` | 현재 이벤트 저장 |
| `⌘N` / `Ctrl+N` | 새 이벤트 |
| `⌘Z` / `⇧⌘Z` | 실행 취소 / 다시 실행 |
| `⌘,` / `Ctrl+,` | 설정 열기 |
| `?` | 전체 단축키 목록 보기 |
| `←` / `→`, `=` / `-` | 파형 이동 / 확대·축소 |
| `End` | 실시간으로 돌아가기 |
| `W` / `.` / `G` / `O` | 파형 / 스펙트럼 / 스펙트로그램 / 입자 운동 전환 |
| `F` | 필터 켜기 / 끄기 |
| `P` / `S` | P파 / S파 도달 피킹 |
| `C` / `D` / `N`, `0`–`4` | 초동 극성 / 피킹 가중치 설정 |

---

## 데이터 및 로그 경로

- **이벤트 및 자동 감시 XML**: `Documents/QuakeNeko/events/` (자동 감시는 `events/auto/`, `QN_EVENTS_DIR` 환경 변수로 재정의 가능)
- **로테이션 로그 폴더** (**로그** 탭 또는 **설정 → 일반**에서 원클릭으로 열기, `QN_LOG_DIR` 환경 변수로 재정의 가능):
  - macOS: `~/Library/Logs/tw.exptech.quakeneko.desktop/`
  - Windows: `%LOCALAPPDATA%\tw.exptech.quakeneko.desktop\logs\`
  - Linux: `$XDG_DATA_HOME/tw.exptech.quakeneko.desktop/logs/`
- **CMT 그린 함수 저장소**: 앱 리소스에 기본 내장 (`QN_GF_STORE`로 사용자 지정 `GFS1` 또는 `GFS2` `.bin.zst` 파일 지정 가능)

---

## 개발 및 빌드

### 요구 사항
- **Rust** `1.95+` (Edition 2024)
- **Bun** `1.2+`
- Linux 빌드 시 WebKitGTK / GTK3 개발 패키지 필요 ([.github/workflows/ci.yml](.github/workflows/ci.yml) 참조)

### 명령어

```bash
# 데스크톱 개발 모드 실행
cd apps/desktop
bun install
bun run tauri dev

# 프런트엔드 검사 (Lint / 타입 검사 / 단위 테스트 / 프로덕션 빌드)
bun run lint
bun run typecheck
bun run test
bun run build

# Rust 워크스페이스 검사 및 테스트 (저장소 루트)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## 저장소 구조

```text
QuakeNeko/
├── apps/desktop/        # Tauri 2 데스크톱 셸 (src-tauri) 및 React + WebGL2 프런트엔드 (src)
├── assets/              # 자동 피커 ONNX 모델, 대만 속도 모델, 지역 그린 함수 저장소 (GFS2)
├── crates/
│   ├── qn-core/         # 공용 지진학 타입 (Trace, Pick, Event, CMT, 구면 기하)
│   ├── qn-dsp/          # 신호 처리 (Butterworth, FFT, 기기 응답 제거, Wood-Anderson)
│   ├── qn-mseed/        # MiniSEED 2/3 파서
│   ├── qn-net/          # SeedLink, FDSN (StationXML / Dataselect / Event), SNTP
│   ├── qn-picker/       # 딥러닝 (ONNX) 자동 위상 피커
│   ├── qn-velocity/     # 1-D 및 3-D (TW-PS-H14) 주시표 엔진
│   ├── qn-locate/       # 격자 연관 분석 및 HYPO71 / Geiger 진원 결정기
│   ├── qn-magnitude/    # ML, ML*, Mw, CMT Mw*, Mpd, Md, Mj, mb, mB_BB, Ms_20, Ms_BB 계산기
│   ├── qn-pipeline/     # 배치 및 실시간 자동 감시 파이프라인, QuakeML / XML 보고서
│   └── qn-engine/       # 비동기 데스크톱 엔진, 파형 캐시, 다중 형식 입출력, 바이너리 프레임
└── docs/                # 아키텍처 및 설계 문서
```

---

## 라이선스

이 프로젝트는 **[GNU Affero General Public License v3.0 (AGPL-3.0-only)](LICENSE)** 라이선스로 배포됩니다.
