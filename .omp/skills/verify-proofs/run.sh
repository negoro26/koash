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
  grep -v '^$' "$here/coverage.tsv"
}

state="$here/.state"

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

covered_files() {
  git ls-files --cached --others --exclude-standard -- "$@" | sort
}

snapshot() {
  local want=${1:-all} check files symbols f
  while IFS=$'\t' read -r check files symbols; do
    [ "$want" = all ] || [ "$want" = "$check" ] || continue
    for f in $(covered_files $files); do
      printf '%s\t%s\t%s\n' "$check" "$f" "$(git hash-object -- "$f")"
    done
  done < <(table)
}

content_hash() {
  {
    snapshot
    local f
    for f in $(git ls-files --cached --others --exclude-standard proofs); do
      printf 'proofs\t%s\t%s\n' "$f" "$(git hash-object -- "$f")"
    done
    for f in coverage.tsv break.py run.sh; do
      printf 'skill\t%s\t%s\n' "$f" "$(git hash-object -- "$here/$f")"
    done
  } | sha256sum | cut -d' ' -f1
}

stamp() {
  mkdir -p "$state"
  content_hash > "$state/$1"
}

lint() {
  step "lint coverage.tsv and break.py"
  local tool
  for tool in git cargo python3 lake; do
    command -v "$tool" > /dev/null || fail "$tool is not on PATH; Lean comes from elan (~/.elan/bin), toolchains are pinned by proofs/*/lean-toolchain"
  done
  local check files symbols p symbol targets
  while IFS=$'\t' read -r check files symbols; do
    for p in $files; do
      [ -n "$(covered_files "$p")" ] || fail "coverage.tsv: $check path $p has no files; find where the code moved (git log --follow) and update the row"
    done
    for symbol in $symbols; do
      git grep -qF -e "$symbol" -- crates || fail "coverage.tsv: $check symbol $symbol appears nowhere in crates; update the row to the new name"
    done
    cut -f1 "$here/sync.tsv" | grep -qx "$check" || fail "sync.tsv has no record for $check; run run.sh all, break.py all, then run.sh sync"
  done < <(table)
  python3 "$here/break.py" verify || exit 1
  targets=$(table | cut -f1 | sed 's/-.*//' | sort -u)
  [ "$targets" = "$(python3 "$here/break.py" list | cut -f2 | sort -u)" ] ||
    fail "every check in coverage.tsv needs a break in break.py, and every break needs a check; coverage targets: $(echo $targets)"
}

drift() {
  local check files symbols changed=0 diffs p symbol
  while IFS=$'\t' read -r check files symbols; do
    [ -n "${1:-}" ] && [ "$1" != all ] && [ "$1" != "$check" ] && continue
    step "$check: covered files against sync.tsv"
    diffs=$(awk -F'\t' -v want="$check" '
      FILENAME == ARGV[1] { if ($1 == want) old[$2] = $3; next }
      { if (!($2 in old)) print "ADDED   " $2; else if (old[$2] != $3) print "CHANGED " $2; delete old[$2] }
      END { for (f in old) print "REMOVED " f }' "$here/sync.tsv" <(snapshot "$check") | sort)
    if [ -n "$diffs" ]; then
      changed=1
      printf '%s\n' "$diffs"
    fi
    step "$check: other crates that mention its symbols"
    local pattern=() excludes=()
    for symbol in $symbols; do pattern+=(-e "$symbol"); done
    for p in $files; do excludes+=(":!$p"); done
    git grep -nF "${pattern[@]}" -- crates "${excludes[@]}" || true
  done < <(table)
  if [ "$changed" = 1 ]; then
    echo "DRIFT: covered files differ from sync.tsv; read the diffs against the last sync (git diff), run run.sh all and break.py all, then run.sh sync" >&2
    exit 1
  fi
}

sync() {
  local now
  now=$(content_hash)
  [ -f "$state/all" ] && [ "$(cat "$state/all")" = "$now" ] ||
    fail "refusing to sync: run.sh all has not passed on this exact content; run it"
  [ -f "$state/breaks" ] && [ "$(cat "$state/breaks")" = "$now" ] ||
    fail "refusing to sync: break.py all has not passed on this exact content; run python3 .omp/skills/verify-proofs/break.py all"
  snapshot > "$here/sync.tsv"
  echo "sync.tsv rewritten for $(wc -l < "$here/sync.tsv") files"
}

case "${1:-all}" in
  lint) lint ;;
  sync) sync ;;
  snapshot) snapshot "${2:-all}" ;;
  stamp) stamp "$2" ;;
  glob) glob ;;
  window) window ;;
  grep) grep_check ;;
  late) late ;;
  drift) drift "${2:-all}" ;;
  all)
    lint
    glob
    window
    grep_check
    late
    stamp all
    ;;
  *)
    echo "usage: run.sh [all|lint|glob|window|grep|late|drift [check]|sync]" >&2
    exit 2
    ;;
esac
