#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

mode="${1:-all}"
step() { printf '\n== %s\n' "$*"; }

run_lint() {
  bash scripts/hard-constraints.sh
  step "rustfmt"
  cargo fmt --all --check
  step "taplo"
  taplo fmt --check
  step "typos"
  typos
  step "comment budget"
  comments=$(git grep -hE '^\s*//' -- 'crates/*.rs' | wc -l)
  budget=$(cat scripts/comment-budget)
  if ((comments > budget)); then
    echo "crates/ has $comments comment lines, budget is $budget." >&2
    echo "Keep a comment only for a why the code cannot show. Delete the rest." >&2
    exit 1
  fi
  echo "$comments of $budget comment lines"
  step "cargo-deny"
  cargo deny --locked check
  step "cargo-machete"
  cargo machete
}

run_build_and_test() {
  step "clippy"
  cargo clippy --workspace --all-targets --locked -- -D warnings
  step "tests"
  cargo nextest run --workspace --locked
  step "real-binary checks"
  cargo build --locked --bin koa
  koa="$(realpath "${CARGO_TARGET_DIR:-target}")/debug/koa"
  python3 scripts/run-verify.py "$koa"
  step "fuzz gate"
  python3 scripts/fuzz-gate.py "$koa"
}

case "$mode" in
  all)
    run_lint
    run_build_and_test
    ;;
  --lint-only)
    run_lint
    ;;
  --build-only)
    run_build_and_test
    ;;
  *)
    echo "usage: $0 [--lint-only|--build-only]" >&2
    exit 2
    ;;
esac
