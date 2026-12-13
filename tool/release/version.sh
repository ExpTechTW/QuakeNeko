#!/usr/bin/env bash
# The one place a version is decided. Everything else reads it from here.
#
# Ported from TREM-Lite (tool/release/version.sh).
#
# Five values, deliberately unrelated to each other:
#
#   label   what a human sees                26.1        26w50a
#   train   the release being worked toward  26.1        26.1
#   semver  what Tauri / Cargo compares      26.1.0      26.1.0-26w50a
#   code    a monotonic build ordinal        126000065   126000066
#   date    the day the build was cut        26-12-13    26-12-13
#
# Usage:  eval "$(tool/release/version.sh)"   → QN_LABEL, QN_TRAIN, …
#         tool/release/version.sh --json      → one JSON object
#         tool/release/version.sh --write     → stamp it into the repo
#
# Needs full history: run actions/checkout with `fetch-depth: 0`.
set -euo pipefail

# The code is `1 | yy | commits-this-year`, read straight off the digits:
#
#   126000065  =  generation 1, year 2026, the 65th commit of 2026
#
# Monotonic across years: a new year adds 1,000,000 while the count restarts
# near zero.
readonly SCHEME=1

readonly TZONE='Asia/Taipei'

root="$(git rev-parse --show-toplevel)"

commit_ts="$(git log -1 --format=%ct HEAD)"
stamp() { # <format>
  TZ="$TZONE" date -r "$commit_ts" "+$1" 2>/dev/null ||
    TZ="$TZONE" date -d "@$commit_ts" "+$1"
}

# Asia/Taipei, not UTC. A week here is the week the people who read the label
# are living in, and they are eight hours ahead: computed in UTC, every Monday
# between 00:00 and 08:00 Taipei falls in the *previous* ISO week.
year="$(stamp %y)"
week="$(stamp %V)"
week=$((10#$week)) # %V has a leading zero; the label does not want one.
date="$(stamp %y-%m-%d)"

year_start="$(stamp %Y)-01-01T00:00:00+08:00"
commits="$(git rev-list --count HEAD --since="$year_start")"
code=$((SCHEME * 100000000 + 10#$year * 1000000 + commits))

# `v[0-9]*`, not `git describe --exact-match`. Every published snapshot is
# tagged too (`26w50a`), and describe answers with whichever tag it likes. The
# `v` prefix is the only thing that makes a build a release, and it is the one
# part a human types.
exact_tag="$(git tag --points-at HEAD --list 'v[0-9]*' --sort=-v:refname | head -n 1 || true)"
last_tag="$(git tag --list 'v[0-9]*' --sort=-v:refname | head -n 1 || true)"

letter_for() { # <n>  → a, b, … z, aa
  local i=$(($1 - 1)) out=""
  while :; do
    out="$(printf "\\$(printf '%03o' $((97 + i % 26)))")$out"
    i=$((i / 26 - 1))
    [ "$i" -lt 0 ] && break
  done
  printf '%s' "$out"
}

if [ -n "$exact_tag" ]; then
  # A release: the tag is the label. `26.1.1` advertises as train `26.1`.
  label="${exact_tag#v}"
  if [[ "$label" =~ ^([0-9]+)\.([0-9]+)(\.([0-9]+))?$ ]]; then
    train="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}"
    semver="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.${BASH_REMATCH[4]:-0}"
  else
    train="$label"
    semver="$label"
  fi
else
  # A snapshot. The letter counts the snapshots already *published* this week,
  # so this build is the next one. Published, not committed: a push carries
  # several commits but produces one build.
  prefix="${year}w$(printf '%02d' "$week")"
  n=$(($(git tag --list "${prefix}*" | wc -l | tr -d ' ') + 1))
  label="${prefix}$(letter_for "$n")"
  # Count and tag can disagree — a run whose publish step failed after tagging,
  # a tag deleted by hand. Walking forward keeps the name unique, which is what
  # matters: a duplicate tag fails the release at the last step.
  while git rev-parse -q --verify "refs/tags/$label" >/dev/null; do
    n=$((n + 1))
    label="${prefix}$(letter_for "$n")"
  done

  # The train is the release this snapshot precedes: the next number after the
  # newest tag, or the year's first release if there is not one yet.
  if [ -n "$last_tag" ]; then
    tag_year="${last_tag#v}"
    tag_year="${tag_year%%.*}"
    tag_seq="${last_tag#v}"
    tag_seq="$(printf '%s' "$tag_seq" | cut -d. -f2)"
    if [ "$tag_year" = "$year" ]; then
      train="${year}.$((tag_seq + 1))"
    else
      train="${year}.1"
    fi
  else
    train="${year}.1"
  fi
  # A snapshot is a pre-release of its train, so semver orders it BEFORE the
  # release — which is the real ordering, and stops an updater offering a
  # snapshot to someone on the finished release.
  semver="${train}.0-${label}"
fi

if [ "${1:-}" = "--write" ]; then
  # A build runner must stamp the version the release was *named* for, not one
  # it recomputes: its checkout is shallow, so it cannot count this week's
  # snapshots, and the label would come out wrong. The release workflow
  # therefore passes it down.
  semver="${QN_SEMVER:-$semver}"
  # 1. apps/desktop/package.json (top-level "version")
  perl -0pi -e 's/^(\s*"version":\s*)"[^"]*"/${1}"'"$semver"'"/m' \
    "$root/apps/desktop/package.json"
  # 2. apps/desktop/src-tauri/tauri.conf.json
  CONF="$root/apps/desktop/src-tauri/tauri.conf.json" SEMVER="$semver" bun -e '
    const f = process.env.CONF;
    const c = JSON.parse(await Bun.file(f).text());
    c.version = process.env.SEMVER;
    await Bun.write(f, JSON.stringify(c, null, 2) + "\n");
  '
  # 3. Root Cargo.toml ([workspace.package] version — inherited by all crates
  #    including apps/desktop/src-tauri/Cargo.toml via version.workspace = true)
  perl -0pi -e 's/^version = "[^"]*"/version = "'"$semver"'"/m' \
    "$root/Cargo.toml"
  echo "stamped $semver (label $label, code $code)"
  exit 0
fi

if [ "${1:-}" = "--json" ]; then
  printf '{"label":"%s","train":"%s","semver":"%s","code":%s,"date":"%s"}\n' \
    "$label" "$train" "$semver" "$code" "$date"
else
  printf 'QN_LABEL=%s\nQN_TRAIN=%s\nQN_SEMVER=%s\nQN_CODE=%s\nQN_DATE=%s\n' \
    "$label" "$train" "$semver" "$code" "$date"
fi
