#!/usr/bin/env bash
# Stub-gh tests for tool/release/ci-gate.sh.
#
# A fake `gh` is placed first on PATH. It serves canned GitHub API responses
# from $CI_GATE_TEST_DIR: successive CI-run queries serve
# run-1.json, run-2.json, ... (repeating the last file), and jobs /
# annotations queries serve jobs.json / annotations.json. The gate is run
# with CI_GATE_POLL_SECONDS=0 and a short deadline, so each scenario is a
# single deterministic run.
#
# Usage: bash tool/release/ci-gate-tests.sh
set -uo pipefail

root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
gate="$root/tool/release/ci-gate.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

failures=0
check() { # <name> <expected-exit> <scenario-dir>
  local name="$1" want="$2" dir="$3"
  local out rc
  out="$(PATH="$dir/stub:$PATH" GH_TOKEN=test GITHUB_REPOSITORY=test/repo \
    GITHUB_SHA=deadbeef CI_GATE_DEADLINE_SECONDS="${CI_GATE_TEST_DEADLINE:-1}" \
    CI_GATE_POLL_SECONDS=0 \
    bash "$gate" 2>&1)"; rc=$?
  if [ "$rc" = "$want" ]; then
    echo "PASS $name (exit $rc)"
  else
    echo "FAIL $name: wanted exit $want, got $rc"
    printf '%s\n' "$out" | sed 's/^/  /'
    failures=$((failures + 1))
  fi
}

make_stub() { # <scenario-dir>
  local dir="$1"
  mkdir -p "$dir/stub"
  cat >"$dir/stub/gh" <<'EOF'
#!/usr/bin/env bash
# Stub gh: serve canned responses from the scenario dir (parent of stub/).
scenario="$(cd "$(dirname "$0")/.." && pwd)"
for arg in "$@"; do
  case "$arg" in
  *"/actions/workflows/ci.yml/runs"*)
    # Count CI-run queries; serve run-N.json, repeating the last one.
    n=1
    if [ -f "$scenario/counter" ]; then n=$(( $(cat "$scenario/counter") + 1 )); fi
    printf '%s' "$n" >"$scenario/counter"
    if [ -f "$scenario/run-$n.json" ]; then cat "$scenario/run-$n.json"; exit 0; fi
    last=1
    while [ -f "$scenario/run-$((last + 1)).json" ]; do last=$((last + 1)); done
    cat "$scenario/run-$last.json"
    exit 0
    ;;
  *"/attempts/"*"/jobs")
    cat "$scenario/jobs.json" 2>/dev/null || printf '{"jobs":[]}'
    exit 0
    ;;
  *"/check-runs/"*"/annotations")
    # Per-check-run files (annotations-<id>.json) take precedence so a
    # mixed starved+real scenario can starve one job and not the other.
    for arg in "$@"; do
      case "$arg" in
      *"/check-runs/"*"/annotations")
        victim="${arg##*/check-runs/}"; victim="${victim%%/*}"
        if [ -f "$scenario/annotations-$victim.json" ]; then
          cat "$scenario/annotations-$victim.json"
          exit 0
        fi
        ;;
      esac
    done
    cat "$scenario/annotations.json" 2>/dev/null || printf '[]'
    exit 0
    ;;
  esac
done
printf 'stub gh: unexpected args: %s\n' "$*" >&2
exit 1
EOF
  chmod +x "$dir/stub/gh"
}

ci_run() { # <conclusion> <status> <attempt>
  printf '{"workflow_runs":[{"id":9001,"conclusion":"%s","status":"%s","run_attempt":%s}]}' "$1" "$2" "$3"
}
ci_run_empty() { printf '{"workflow_runs":[]}' }

mk() { # <name>
  local dir="$work/$1"
  mkdir -p "$dir"
  make_stub "$dir"
  printf '%s' "$dir"
}

# 1. Immediate success.
d="$(mk success)"; printf '%s' "$(ci_run success completed 1)" >"$d/run-1.json"
check "success passes" 0 "$d"

# 2. In-progress, then success.
d="$(mk poll-success)"; printf '%s' "$(ci_run "" in_progress 1)" >"$d/run-1.json"
printf '%s' "$(ci_run success completed 2)" >"$d/run-2.json"
check "in-progress then success passes" 0 "$d"

# 3. Missing, then success.
d="$(mk missing-then-success)"; printf '%s' "$(ci_run_empty)" >"$d/run-1.json"
printf '%s' "$(ci_run success completed 1)" >"$d/run-2.json"
check "missing then success passes" 0 "$d"

# 4. Cancelled fails.
d="$(mk cancelled)"; printf '%s' "$(ci_run cancelled completed 1)" >"$d/run-1.json"
check "cancelled fails" 1 "$d"

# 5. Real failure (non-starved) fails.
d="$(mk real-failure)"
printf '%s' "$(ci_run failure completed 1)" >"$d/run-1.json"
printf '%s' '{"jobs":[{"id":42,"conclusion":"failure"}]}' >"$d/jobs.json"
printf '[]' >"$d/annotations.json"
check "real failure fails" 1 "$d"

# 6. Starved failure on attempt 1, then the re-run succeeds.
d="$(mk starved-then-success)"
printf '%s' "$(ci_run failure completed 1)" >"$d/run-1.json"
printf '%s' "$(ci_run success completed 2)" >"$d/run-2.json"
printf '%s' '{"jobs":[{"id":42,"conclusion":"failure"}]}' >"$d/jobs.json"
printf '%s' '[{"message":"The job was not acquired by Runner of type hosted"}]' >"$d/annotations.json"
check "starved failure waits for rerun" 0 "$d"

# 7. Starved failure on attempt 3 (retry budget exhausted) fails.
d="$(mk starved-attempt3)"
printf '%s' "$(ci_run failure completed 3)" >"$d/run-1.json"
printf '%s' '{"jobs":[{"id":42,"conclusion":"failure"}]}' >"$d/jobs.json"
printf '%s' '[{"message":"The job was not acquired by Runner of type hosted"}]' >"$d/annotations.json"
check "starved failure at attempt 3 fails" 1 "$d"

# 8. Mixed starved + real failure fails.
d="$(mk mixed-failure)"
printf '%s' "$(ci_run failure completed 1)" >"$d/run-1.json"
printf '%s' '{"jobs":[{"id":42,"conclusion":"failure"},{"id":43,"conclusion":"failure"}]}' >"$d/jobs.json"
printf '%s' '[{"message":"The job was not acquired by Runner of type hosted"}]' >"$d/annotations-42.json"
printf '[]' >"$d/annotations-43.json"
check "mixed starved+real failure fails" 1 "$d"

# 9. Missing forever: deadline (1s) expires, gate fails.
d="$(mk missing-forever)"; printf '%s' "$(ci_run_empty)" >"$d/run-1.json"
check "missing past deadline fails" 1 "$d"

if [ "$failures" -ne 0 ]; then
  echo "ci-gate-tests: $failures scenario(s) failed"
  exit 1
fi
echo "ci-gate-tests: all scenarios passed"
