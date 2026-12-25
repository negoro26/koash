#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n== %s\n' "$*"; }

lint() {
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
  step "proof and model drift"
  if ! report=$(bash .omp/skills/verify-proofs/run.sh drift 2>&1); then
    printf '%s\n' "$report" | grep -E '^(CHANGED|ADDED|REMOVED|DRIFT)' >&2
    echo "covered code changed since the proofs were last confirmed: follow .omp/skills/verify-proofs/SKILL.md (run.sh all, break.py all, run.sh sync)" >&2
    exit 1
  fi
  if ! report=$(python3 .omp/skills/verify-policy-ceiling/run.py --drift 2>&1); then
    printf '%s\n' "$report" >&2
    echo "covered code changed since the ceiling model was last confirmed: follow .omp/skills/verify-policy-ceiling/SKILL.md (run.py --all, run.py --sync)" >&2
    exit 1
  fi
  echo "proofs and the ceiling model match the covered code"
  step "regex features"
  if cargo tree --locked -e features -i regex-automata --depth 1 | grep -qF 'feature "dfa-build"'; then
    echo "regex-automata dfa-build is enabled again; a dependency turned on regex-automata default features (130 KiB of code and a slower Unicode regex start) - find it with cargo tree -e features -i regex-automata and drop or replace that dependency" >&2
    exit 1
  fi
  step "clippy"
  cargo clippy --workspace --all-targets --locked -- -D warnings
}

tests() {
  cargo build --locked --bin koa
  local bin
  bin=$(cargo test -p shell-cli --test cli --no-run 2>&1 | sed -n 's/.*(\(.*\)).*/\1/p' | tail -1)
  one() { for _ in $(seq 160); do "$bin" --exact rpc::session::stale_spill_leaves_are_swept_while_the_helper_is_dead 2>&1 | grep -A2 DIAG || true; done; }
  for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do one & done
  wait
  echo "HUNTED"
}

koa_with() {
  cargo build --locked --bin koa
  python3 "$1" "$(realpath "${CARGO_TARGET_DIR:-target}")/debug/koa" "${@:2}"
}

binary() { koa_with scripts/run-verify.py "$@"; }
fuzz() { koa_with scripts/fuzz-gate.py; }

platform() {
  local volume image=/tmp/koa-btrfs.img
  rustup target add x86_64-unknown-linux-musl
  cargo build --locked --target x86_64-unknown-linux-musl --bin koa
  volume=$(mktemp -d)
  truncate -s 2G "$image"
  mkfs.btrfs -q "$image"
  sudo mount -o loop "$image" "$volume"
  sudo chown "$USER" "$volume"
  KOA_TEST_REFLINK_DIR=$volume cargo nextest run -p shell-cli --test cli --locked a_file_over_the_copy_budget
  sudo umount "$volume"
  rm "$image"
}

speed() {
  local main=~/.cache/koa-speed/koa new tree
  export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
  command -v valgrind >/dev/null || sudo apt-get install -qq -y --no-install-recommends valgrind >/dev/null
  cargo build --locked --release --bin koa
  new=$(realpath "${CARGO_TARGET_DIR:-target}")/release/koa
  mkdir -p "${main%/*}"
  if [[ ${GITHUB_REF:-} == refs/heads/main ]]; then
    cp "$new" "$main"
  elif [[ ! -e $main ]]; then
    git fetch -q origin main
    tree=$(mktemp -d)
    git archive FETCH_HEAD | tar -x -C "$tree"
    (cd "$tree" && cargo build --locked --release --bin koa --target-dir "$tree/target")
    cp "$tree/target/release/koa" "$main"
    rm -r "$tree"
  fi
  python3 scripts/instructions.py "$main" "$new"
}

all() {
  local logs failed=0 pids=() name
  logs=$(mktemp -d)
  for name in lint tests binary fuzz; do
    "$0" "$name" >"$logs/$name" 2>&1 &
    pids+=("$name:$!")
  done
  for name in "${pids[@]}"; do
    wait "${name#*:}" && continue
    failed=1
    cat "$logs/${name%:*}"
  done
  rm -r "$logs"
  ((failed)) || echo "lint, tests, binary checks and fuzz gate passed"
  return "$failed"
}

case "${1:-all}" in
  all | lint | tests | binary | fuzz | platform | speed) "${@:-all}" ;;
  *)
    echo "usage: $0 [lint | tests [N/M] | binary [N/M] | fuzz | platform | speed]" >&2
    exit 2
    ;;
esac
