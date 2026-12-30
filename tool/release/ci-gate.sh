#!/usr/bin/env bash
# Fail-closed CI gate for snapshot publishes.
#
# publish must not run until the CI run for the exact same SHA has succeeded.
# This script polls, via the GitHub API, the latest `push` CI run for
# $GITHUB_SHA (the `ci.yml` workflow) and exits 0 only on `success`.
#
#   success                          -> pass
#   queued / in_progress / pending   -> poll until the deadline
#   missing (no run yet)            -> poll until the deadline, then fail
#   cancelled                       -> fail
#   failure                         -> fail, except starvation (see below)
#
# Starvation: a run whose failed/cancelled jobs all failed only because no
# hosted runner was acquired ("not acquired by Runner") is not a real CI
# failure. retry.yml re-runs exactly those jobs (up to attempt 3). So when
# every failed/cancelled job of the latest run is proven starved and the run
# is below attempt 3, this gate polls for the re-run instead of failing.
# Any non-starved failure, an unprovable starvation claim, or attempt >= 3
# fails closed. This mirrors the starvation check in .github/workflows/retry.yml.
#
# Configuration (environment):
#   GH_TOKEN                  required, actions: read
#   GITHUB_REPOSITORY        required, owner/repo
#   GITHUB_SHA               required, the SHA being published
#   CI_GATE_DEADLINE_SECONDS default 14400 (4h): give up after this
#   CI_GATE_POLL_SECONDS     default 60: interval between polls
#
# Tests: tool/release/ci-gate-tests.sh (stub `gh` on PATH).
set -euo pipefail

repo="${GITHUB_REPOSITORY:-}"
sha="${GITHUB_SHA:-}"
if [ -z "$repo" ] || [ -z "$sha" ]; then
  echo "::error::ci-gate: GITHUB_REPOSITORY and GITHUB_SHA are required" >&2
  exit 2
fi
if [ -z "${GH_TOKEN:-}" ]; then
  echo "::error::ci-gate: GH_TOKEN is required" >&2
  exit 2
fi

deadline_seconds="${CI_GATE_DEADLINE_SECONDS:-14400}"
poll_seconds="${CI_GATE_POLL_SECONDS:-60}"
case "$deadline_seconds" in
'' | *[!0-9]*) deadline_seconds=14400 ;;
esac
case "$poll_seconds" in
'' | *[!0-9]*) poll_seconds=60 ;;
esac

start_epoch="$(date +%s)"
deadline_epoch=$((start_epoch + deadline_seconds))

# Extract "id<TAB>conclusion<TAB>status<TAB>run_attempt" for the first
# (latest) workflow run in a ci.yml runs response, or NONE if there is none.
parse_latest_run() {
  python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    print("BAD")
    sys.exit(0)
runs = d.get("workflow_runs") if isinstance(d, dict) else None
if not runs:
    print("NONE")
    sys.exit(0)
r = runs[0]
print("{}\t{}\t{}\t{}".format(
    r.get("id", ""), r.get("conclusion", "") or "", r.get("status", "") or "",
    r.get("run_attempt", "")))
'
}

# Print the ids of failed/cancelled jobs in a run-attempt jobs response.
parse_failed_jobs() {
  python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(0)
jobs = d.get("jobs") if isinstance(d, dict) else None
if not isinstance(jobs, list):
    sys.exit(0)
for j in jobs:
    if j.get("conclusion") in ("failure", "cancelled"):
        print(j.get("id", ""))
'
}

is_starved() { # <check-run id>
  local body
  body="$(gh api "repos/$repo/check-runs/$1/annotations" 2>/dev/null || true)"
  # retry.yml: the annotation message is the only evidence a job never got a runner.
  grep -q "not acquired by Runner" <<<"$body"
}

all_failed_jobs_starved() { # <run id> <attempt>
  local job_ids
  job_ids="$(gh api "repos/$repo/actions/runs/$1/attempts/$2/jobs" 2>/dev/null |
    parse_failed_jobs || true)"
  if [ -z "${job_ids//[[:space:]]/}" ]; then
    # No failed/cancelled jobs to inspect: cannot prove starvation. Fail closed.
    return 1
  fi
  for id in $job_ids; do
    if ! is_starved "$id"; then
      return 1
    fi
  done
  return 0
}

while :; do
  response="$(gh api "repos/$repo/actions/workflows/ci.yml/runs?head_sha=$sha&event=push" 2>/dev/null || true)"
  verdict="$(printf '%s' "$response" | parse_latest_run || true)"
  case "$verdict" in
  *$'\t'success$'\t'* | *$'\t'success')
    echo "ci-gate: CI succeeded for $sha"
    exit 0
    ;;
  *$'\t'failure$'\t'* | *$'\t'failure' | *$'\t'cancelled$'\t'* | *$'\t'cancelled)
    # Terminal bad conclusion. Starvation may still excuse a failure (see
    # header); cancelled is always terminal per the gate spec.
    run_id="${verdict%%$'\t'*}"
    attempt="${verdict##*$'\t'}"
    if [[ "$verdict" == *$'\t'failure* ]] && [[ "$attempt" =~ ^[0-9]+$ ]] && [ "$attempt" -lt 3 ]; then
      if all_failed_jobs_starved "$run_id" "$attempt"; then
        echo "::warning::ci-gate: CI run $run_id attempt $attempt failed only through runner starvation; waiting for retry.yml to re-run it" >&2
      else
        echo "::error::ci-gate: CI run $run_id attempt $attempt failed" >&2
        exit 1
      fi
    else
      echo "::error::ci-gate: CI run $run_id is ${verdict#*$'\t'}" >&2
      exit 1
    fi
    ;;
  *$'\t'failed* | *$'\t'cancelled* | *$'\t'failure* | *$'\t'cancelled*)
    echo "::error::ci-gate: CI run is ${verdict#*$'\t'}" >&2
    exit 1
    ;;
  NONE | BAD | '')
    echo "::warning::ci-gate: no CI run for $sha yet (or the query failed); waiting" >&2
    ;;
  *)
    # queued / in_progress / pending / unknown non-terminal status: wait.
    echo "::warning::ci-gate: CI run for $sha is not finished yet (${verdict#*$'\t'}); waiting" >&2
    ;;
  esac

  if [ "$(date +%s)" -ge "$deadline_epoch" ]; then
    echo "::error::ci-gate: deadline (${deadline_seconds}s) reached without CI success for $sha" >&2
    exit 1
  fi
  sleep "$poll_seconds"
done
