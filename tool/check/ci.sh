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

# Always honor the repository's rust-toolchain.toml rather than an ambient shell override.
unset RUSTUP_TOOLCHAIN

root="$(git rev-parse --show-toplevel)"
cd "$root"

run_frontend() {
  echo "==> [frontend] lint, typecheck (tsc -b), test & build"
  (
    cd "$root/apps/desktop"
    if command -v bun >/dev/null 2>&1; then
      bun run lint
      bun run typecheck
      bun run test
      bun run build
    else
      ./node_modules/.bin/oxlint
      ./node_modules/.bin/tsc -b --pretty false
      ./node_modules/.bin/vitest run
      ./node_modules/.bin/tsc -b && ./node_modules/.bin/vite build
    fi
  )
}

run_rust_fmt() {
  echo "==> [rust] $(rustc --version)"
  echo "==> [rust] cargo fmt --all -- --check"
  cargo fmt --all -- --check
}

run_rust_clippy() {
  echo "==> [rust] cargo clippy --workspace --all-targets -- -D warnings"
  cargo clippy --workspace --all-targets -- -D warnings
}

run_rust_test() {
  echo "==> [rust] cargo test --workspace (CI suite)"
  cargo test --workspace --exclude qn-map --exclude qn-waveview --exclude quakeneko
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
