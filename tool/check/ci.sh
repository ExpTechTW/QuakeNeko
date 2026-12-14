#!/usr/bin/env bash
# Single source of truth for local and CI verification checks.
#
# Usage:
#   tool/check/ci.sh                # full CI parity (frontend + rust fmt/clippy/test)
#   tool/check/ci.sh --fast         # format, lint, typecheck, build, clippy (skip rust tests)
#   tool/check/ci.sh --frontend     # frontend lint, typecheck (tsc -b), test, build
#   tool/check/ci.sh --rust         # rust fmt, clippy, unit + integration tests
#   tool/check/ci.sh --rust-fmt     # cargo fmt --all -- --check
#   tool/check/ci.sh --rust-clippy  # cargo clippy --workspace --all-targets -- -D warnings
#   tool/check/ci.sh --rust-test    # cargo test (exact CI crate selection)
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
cd "$root"

# Run toolchain binaries through `mise exec --` so local runs and GitHub Actions
# always use the exact `bun` and `rust` versions pinned in `mise.toml`, even if
# an ambient shell overrides `RUSTUP_TOOLCHAIN` or caches an older `PATH`.
run_tool() {
  if command -v mise >/dev/null 2>&1; then
    mise exec -- "$@"
  else
    unset RUSTUP_TOOLCHAIN
    "$@"
  fi
}

run_frontend() {
  echo "==> [frontend] bun $(run_tool bun --version)"
  echo "==> [frontend] lint, typecheck (tsc -b), test & build"
  (
    cd "$root/apps/desktop"
    run_tool bun run lint
    run_tool bun run typecheck
    run_tool bun run test
    run_tool bun run build
  )
}

run_rust_fmt() {
  echo "==> [rust] $(run_tool rustc --version)"
  echo "==> [rust] cargo fmt --all -- --check"
  run_tool cargo fmt --all -- --check
}

run_rust_clippy() {
  echo "==> [rust] cargo clippy --workspace (desktop + core crates) --all-targets -- -D warnings"
  run_tool cargo clippy --workspace --exclude qn-map --exclude qn-waveview --exclude quakeneko --all-targets -- -D warnings
}

run_rust_test() {
  echo "==> [rust] cargo test --workspace (CI suite)"
  run_tool cargo test --workspace --exclude qn-map --exclude qn-waveview --exclude quakeneko
}

mode="${1:-all}"
case "$mode" in
  all)
    run_frontend
    run_rust_fmt
    run_rust_clippy
    run_rust_test
    ;;
  --fast)
    run_frontend
    run_rust_fmt
    run_rust_clippy
    ;;
  --frontend)
    run_frontend
    ;;
  --rust)
    run_rust_fmt
    run_rust_clippy
    run_rust_test
    ;;
  --rust-fmt)
    run_rust_fmt
    ;;
  --rust-clippy)
    run_rust_clippy
    ;;
  --rust-test)
    run_rust_test
    ;;
  -h|--help)
    sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
    ;;
  *)
    echo "unknown option: $mode" >&2
    exit 2
    ;;
esac

echo "ci check ($mode): OK"
