#!/usr/bin/env bash
# Builds a release note out of the changelog lines its commits declare.
#
# Ported from TREM-Lite (tool/release/notes.sh). A commit says what belongs in
# the changelog by carrying one line per entry:
#
#     New(zh-Hant): 支援匯入 MiniSEED 檔案並於獨立檔案視窗檢視與自動挑選
#     New(en-US): support opening MiniSEED files in an isolated file-mode window
#     Fix(zh-Hant): 修正切換濾波器時頻譜圖畫面未更新的問題
#     Fix(en-US): apply the display filter to spectrogram, spectra, and particle-motion rows
#
# Usage:  tool/release/notes.sh <label> <code> [--release]
#         tool/release/notes.sh --any [<range>]
set -euo pipefail

if [ "${1:-}" = "--any" ]; then
  mode=any
  any_range="${2:-}"
  label="" code="" kind=""
else
  mode=note
  label="${1:?label required}"
  code="${2:?build code required}"
  kind="${3:-}"
fi

# The primary language, printed unfolded. Every other language is published in
# its own folded block.
readonly PRIMARY='zh-Hant'

heading_for() { # <category> <locale>
  case "$2::$1" in
  zh-Hant::New | zh-Hant-HK::New) printf '🌟 新功能' ;;
  zh-Hant::Optimization | zh-Hant-HK::Optimization) printf '🔌 最佳化' ;;
  zh-Hant::Fix | zh-Hant-HK::Fix) printf '🐞 錯誤修正' ;;
  zh-Hans::New) printf '🌟 新功能' ;;
  zh-Hans::Optimization) printf '🔌 优化' ;;
  zh-Hans::Fix) printf '🐞 错误修复' ;;
  ja-JP::New) printf '🌟 新機能' ;;
  ja-JP::Optimization) printf '🔌 改善' ;;
  ja-JP::Fix) printf '🐞 不具合修正' ;;
  *::New) printf '🌟 New features' ;;
  *::Optimization) printf '🔌 Improvements' ;;
  *::Fix) printf '🐞 Bug fixes' ;;
  esac
}

language_name() { # <locale>
  case "$1" in
  en-US) printf 'English' ;;
  ja-JP) printf '日本語' ;;
  ko-KR) printf '한국어' ;;
  zh-Hans) printf '简体中文' ;;
  zh-Hant-HK) printf '繁體中文（香港）' ;;
  *) printf '%s' "$1" ;;
  esac
}

readonly ASSETS='https://raw.githubusercontent.com/ExpTechTW/QuakeNeko/main/.github/assets'
readonly TAG_WINDOWS="![Windows]($ASSETS/windows.svg)"
readonly TAG_MACOS="![macOS]($ASSETS/macos.svg)"
readonly TAG_LINUX="![Linux]($ASSETS/linux.svg)"
readonly TAG_DESKTOP="$TAG_WINDOWS $TAG_MACOS $TAG_LINUX"

platform_tag() { # <sha>
  local platform
  platform="$(git log -1 --format=%b "$1" |
    sed -n 's/^[Pp]latform: *\([a-zA-Z]*\).*/\1/p' | head -n 1 |
    tr '[:upper:]' '[:lower:]')"
  case "$platform" in
  all | desktop) printf '%s ' "$TAG_DESKTOP" ;;
  macos) printf '%s ' "$TAG_MACOS" ;;
  windows) printf '%s ' "$TAG_WINDOWS" ;;
  linux) printf '%s ' "$TAG_LINUX" ;;
  *)
    local why="no Platform: trailer"
    [ -z "$platform" ] || why="an unknown Platform: $platform"
    printf 'notes.sh: %s has changelog entries but %s — see commit.md, 平台 trailer\n' \
      "$(git log -1 --format=%h "$1")" "$why" >&2
    return 1
    ;;
  esac
}

readonly REPO_API='https://api.github.com/repos'
readonly repo_slug="${GITHUB_REPOSITORY:-ExpTechTW/QuakeNeko}"

api_json() { # <path> <python expression over `d`>
  local body status
  body="$(curl -sS --max-time 15 -w '\n%{http_code}' \
    -H 'Accept: application/vnd.github+json' \
    ${GITHUB_TOKEN:+-H "Authorization: Bearer $GITHUB_TOKEN"} \
    "$REPO_API/$repo_slug/$1" 2>/dev/null)" || return 0
  status="${body##*$'\n'}"
  body="${body%$'\n'*}"

  case "$status" in
  200) ;;
  403 | 429)
    printf 'notes.sh: GitHub rate-limited %s (HTTP %s) — attribution will be incomplete\n' \
      "$1" "$status" >&2
    return 0
    ;;
  *)
    printf 'notes.sh: GitHub returned HTTP %s for %s\n' "$status" "$1" >&2
    return 0
    ;;
  esac

  printf '%s' "$body" | python3 -c "
import json,sys
try: d = json.load(sys.stdin)
except Exception: raise SystemExit
$2" 2>/dev/null || true
}

authors_of() { # <sha>
  local sha="$1" logins="" trailer

  trailer="$(git log -1 --format=%b "$sha" |
    sed -n 's/^[Cc]o-authored-by: *\(.*\) <\(.*\)>.*/\2|\1/p')"
  while IFS='|' read -r email name; do
    [ -n "$name" ] || continue
    case "$email" in
    *+*@users.noreply.github.com) logins="$logins ${email#*+}" ;;
    *) logins="$logins $name" ;;
    esac
  done <<EOF
$trailer
EOF
  logins="$(printf '%s' "${logins# }" | tr ' ' '\n' | sed 's/@users.noreply.github.com//' |
    grep -v '^$' | awk '!seen[$0]++' | tr '\n' ' ')"

  if [ -z "${logins// /}" ]; then
    logins="$(api_json "commits/$sha" "print(d['author']['login'] if d.get('author') else '')")"
  fi
  if [ -z "${logins// /}" ]; then
    printf '%s' "$(git log -1 --format=%an "$sha")"
    return
  fi
  printf '%s' "$(printf '%s' "${logins% }" | sed 's/[^ ][^ ]*/@&/g; s/ /, /g')"
}

first_seen_in() { # <sha>
  [ "$kind" = "--release" ] || return 0
  git tag --list '[0-9][0-9]w[0-9][0-9]*' --contains "$1" 2>/dev/null |
    snapshot_order | head -n 1
}

snapshot_order() {
  awk '{ letters = $0; sub(/^[0-9]+w[0-9]+/, "", letters)
         printf "%s %03d %s %s\n", substr($0, 1, length($0) - length(letters)), length(letters), letters, $0 }' |
    sort | awk '{ print $NF }'
}

if [ "$kind" = "--release" ]; then
  since="$(git tag --list 'v[0-9]*' --sort=-v:refname |
    grep -v "^v${label}\$" | head -n 1 || true)"
else
  since="$(git describe --tags --abbrev=0 HEAD^ 2>/dev/null || true)"
fi
range="${since:+$since..}HEAD"
[ "$mode" = any ] && [ -n "$any_range" ] && range="$any_range"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

readonly LINE_RE='^(New|Optimization|Fix)\(([A-Za-z]{2,3}(-[A-Za-z0-9]+)*)\):[[:space:]]*(.+)$'

locales=""
for sha in $(git rev-list --no-merges --reverse "$range" 2>/dev/null); do
  body="$(git log -1 --format=%b "$sha" | awk '
    /^[[:space:]]+[^[:space:]]/ && held { sub(/^[[:space:]]+/, " "); printf "%s", $0; next }
    { if (held) printf "\n"; printf "%s", $0; held = 1 }
    END { if (held) printf "\n" }
  ')"
  # No pipe: under `pipefail` one into `grep -q` fails at random, and the commit
  # is then missing from the note without a word.
  grep -Eq "$LINE_RE" <<<"$body" || continue
  [ "$mode" = any ] && exit 0

  tag="$(platform_tag "$sha")"
  who="$(authors_of "$sha")"
  short="$(git log -1 --format=%h "$sha")"
  snapshot="$(first_seen_in "$sha")"

  while IFS= read -r line; do
    grep -Eq "$LINE_RE" <<<"$line" || continue
    category="$(printf '%s' "$line" | sed -E "s/$LINE_RE/\\1/")"
    locale="$(printf '%s' "$line" | sed -E "s/$LINE_RE/\\2/")"
    text="$(printf '%s' "$line" | sed -E "s/$LINE_RE/\\4/")"
    printf -- '- %s%s — %s ([`%s`](https://github.com/%s/commit/%s))%s\n' \
      "$tag" "$text" "$who" "$short" "$repo_slug" "$sha" \
      "${snapshot:+ · \`$snapshot\`}" \
      >>"$work/$category.$locale"
    case " $locales " in
    *" $locale "*) ;;
    *) locales="$locales $locale" ;;
    esac
  done <<EOF
$body
EOF
done

[ "$mode" = any ] && exit 1

ordered_locales() {
  printf '%s\n' "$PRIMARY"
  for l in $locales; do
    [ "$l" = "$PRIMARY" ] || printf '%s\n' "$l"
  done | sort
}

section() { # <locale>
  local any=0 c file
  for c in New Optimization Fix; do
    file="$work/$c.$1"
    [ -s "$file" ] || continue
    any=1
    printf '### %s\n\n' "$(heading_for "$c" "$1")"
    cat "$file"
    printf '\n'
  done
  if [ "$any" -eq 0 ]; then
    if [ "$1" = "$PRIMARY" ]; then
      printf '_沒有使用者可見的變更。_\n\n'
    else
      printf '_No user-facing changes._\n\n'
    fi
  fi
}

{
  if [ "$kind" = "--release" ]; then
    [ -n "$since" ] && printf '_自 %s 以來的全部變更。_\n\n' "$since"
  else
    printf '_快照，取自 main 的 `%s`。未經審查，可能有問題。_\n\n' \
      "$(git rev-parse --short HEAD)"
  fi

  section "$PRIMARY"

  for locale in $(ordered_locales); do
    [ "$locale" = "$PRIMARY" ] && continue
    printf '<details>\n<summary>%s</summary>\n\n' "$(language_name "$locale")"
    section "$locale"
    printf '</details>\n\n'
  done

  if [ "$kind" = "--release" ] && [ -n "$since" ]; then
    printf -- '---\n\n'
    printf '**完整差異 / Full changelog**: https://github.com/%s/compare/%s...v%s\n\n' \
      "$repo_slug" "$since" "$label"
  fi

  printf '<!-- quakeneko-build: %s -->\n' "$code"
}
