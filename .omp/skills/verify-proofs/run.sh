#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$here" rev-parse --show-toplevel)"
cd "$root"
export PATH="$HOME/.elan/bin:$PATH"

scrub=()
while IFS= read -r name; do
  scrub+=(-u "$name")
done < <(compgen -e | grep '^KOA_' | grep -vxE 'KOA_PAIRS|KOA_LEAN_PAIRS' || true)
clean() { env "${scrub[@]}" "$@"; }

step() { printf '\n== %s\n' "$*" >&2; }

lean_audit() {
  local dir=$1 out
  step "lake build $dir"
  out=$(cd "$dir" && lake build 2>&1) || { printf '%s\n' "$out"; exit 1; }
  if printf '%s\n' "$out" | grep -qiE 'sorry|error'; then
    printf '%s\n' "$out"
    echo "FAIL: $dir builds with sorry or errors" >&2
    exit 1
  fi
  local allowed='^info: .*depends on axioms: \[(propext|Classical\.choice|Quot\.sound)(, (propext|Classical\.choice|Quot\.sound))*\]$'
  local printed
  printed=$(printf '%s\n' "$out" | grep -c 'depends on axioms' || true)
  local wanted
  wanted=$(grep -rh '^#print axioms' "$dir" --include='*.lean' --exclude-dir=.lake | wc -l)
  if [ "$printed" -ne "$wanted" ]; then
    printf '%s\n' "$out"
    echo "FAIL: $dir printed $printed axiom reports, sources ask for $wanted" >&2
    exit 1
  fi
  if printf '%s\n' "$out" | grep 'depends on axioms' | grep -vE "$allowed"; then
    echo "FAIL: a theorem in $dir depends on an axiom beyond propext, Classical.choice, Quot.sound" >&2
    exit 1
  fi
  echo "$printed theorems, standard axioms only"
}

koa_bin() {
  step "cargo build koa"
  cargo build --locked --bin koa
  realpath "${CARGO_TARGET_DIR:-target}/debug/koa"
}

glob() {
  lean_audit proofs/glob
  local ref="$root/proofs/glob/.lake/build/bin/globref"
  test -x "$ref" || { echo "FAIL: $ref missing after lake build" >&2; exit 1; }
  step "cargo test pattern (Rust fast paths vs Rust spec, and vs the Lean globref)"
  clean KOA_LEAN_REF="$ref" cargo test --locked -p shell-kernel --lib pattern::
}

cli() {
  step "cargo test fusion::$1"
  clean cargo test --locked -p shell-cli --test cli "fusion::$1"
}

window() {
  lean_audit proofs/fusion
  step "lake build fusion-ref"
  local built
  built=$(cd proofs/fusion && lake build fusion-ref 2>&1) || { printf '%s\n' "$built"; exit 1; }
  local koa
  koa=$(koa_bin)
  for seed in 1 2; do
    step "differential.py seed $seed"
    clean python3 proofs/fusion/differential.py "$koa" "${CASES:-300}" "$seed"
  done
  cli fused_windows
}

grep_check() {
  lean_audit proofs/fusion
  cli fused_grep
}

late() {
  lean_audit proofs/fusion
  cli late_materialized_ls
}

table() {
  sed -n 's/^| `\([a-z-]*\)` | `\([0-9a-f]\{7,\}\)` | \(.*\) | \(.*\) |$/\1\t\2\t\3\t\4/p' "$here/SKILL.md"
}

drift() {
  local check sync files symbols
  while IFS=$'\t' read -r check sync files symbols; do
    [ -n "${1:-}" ] && [ "$1" != all ] && [ "$1" != "$check" ] && continue
    local paths=()
    while IFS= read -r p; do paths+=("$p"); done < <(printf '%s\n' "$files" | grep -o '`[^`]*`' | tr -d '`')
    step "$check: covered files changed since $sync"
    git diff --stat --find-renames "$sync" HEAD -- "${paths[@]}" || true
    git diff --stat --find-renames HEAD -- "${paths[@]}" || true
    step "$check: new files under covered paths since $sync"
    git diff --name-status --diff-filter=ARD "$sync" HEAD -- "${paths[@]}" || true
    step "$check: other crates that mention its symbols"
    local pattern=()
    for symbol in $(printf '%s' "$symbols" | tr -d '`'); do pattern+=(-e "$symbol"); done
    local excludes=()
    for p in "${paths[@]}"; do excludes+=(":!$p"); done
    git grep -nF "${pattern[@]}" -- crates "${excludes[@]}" || true
  done < <(table)
}

case "${1:-all}" in
  glob) glob ;;
  window) window ;;
  grep) grep_check ;;
  late) late ;;
  drift) drift "${2:-all}" ;;
  all)
    glob
    window
    grep_check
    late
    ;;
  *)
    echo "usage: run.sh [all|glob|window|grep|late|drift [check]]" >&2
    exit 2
    ;;
esac
