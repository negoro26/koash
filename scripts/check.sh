#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

mode="${1:-all}"
step() { printf '\n== %s\n' "$*"; }

run_lint() {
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
  python3 - "$koa" \
    scripts/verify-cat-fusion.py \
    scripts/verify-autosuggest.py \
    scripts/verify-alias.py \
    scripts/verify-hangup.py \
    scripts/verify-typeahead.py \
    scripts/verify-ls-cells.py \
    scripts/verify-ps-ls.py \
    scripts/verify-fallback.py \
    scripts/verify-posix-params.py \
    scripts/verify-subst-arith.py \
    scripts/verify-control-flow.py \
    scripts/verify-flags.py \
    scripts/verify-formats.py \
    scripts/verify-type-dirstack.py \
    scripts/verify-set.py \
    scripts/verify-table-verbs.py \
    scripts/verify-globstar.py \
    scripts/verify-fit.py \
    scripts/verify-stream.py \
    scripts/verify-agent-safety.py \
    scripts/verify-koa-sock.py \
    scripts/verify-redirect-text.py \
    scripts/verify-invariants.py \
    scripts/verify-json.py <<'PY'
import concurrent.futures
import os
import subprocess
import sys
import time

koa = sys.argv[1]
scripts = sys.argv[2:]
workers = min(4, max(2, os.cpu_count() or 2))


def run_one(script):
    start = time.monotonic()
    res = subprocess.run([sys.executable, script, koa], capture_output=True, text=True)
    return script, res.returncode, res.stdout, res.stderr, time.monotonic() - start


failed = []
with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
    for script, rc, out, err, elapsed in pool.map(run_one, scripts):
        label = os.path.basename(script)
        status = "OK" if rc == 0 else f"FAIL({rc})"
        print(f"[{status} {elapsed:.2f}s] {label}")
        if out.strip():
            print(out.rstrip())
        if err.strip():
            print(err.rstrip(), file=sys.stderr)
        if rc != 0:
            failed.append(label)

if failed:
    print(f"failed checks: {', '.join(failed)}", file=sys.stderr)
    sys.exit(1)
PY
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
