#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
  cat >&2 <<'USAGE'
usage:
  scripts/profile.sh samply [-- <koa args>]
  scripts/profile.sh flamegraph [-- <koa args>]
  scripts/profile.sh heaptrack|cachegrind|strace -- <koa args>

Without `-- <koa args>`, samply and flamegraph profile the workloads of
scripts/bench-speed.py and a tight arithmetic loop with a table pipeline.
Release builds with PGO come from scripts/pgo.sh.
USAGE
  exit 2
}

[[ $# -ge 1 ]] || usage
tool=$1
shift

has_args=0
if [[ $# -ge 2 && $1 == "--" ]]; then
  shift
  has_args=1
elif [[ $# -ne 0 ]]; then
  usage
fi
[[ $has_args -eq 1 || $tool == samply || $tool == flamegraph ]] || usage

default_script='i=0; s=0; while [ $i -lt 20000 ]; do s=$((s + i)); i=$((i + 1)); done; ls /usr/bin | where size > 0 | sort-by size | first 20 | count'

RUSTFLAGS="${RUSTFLAGS:-} -C force-frame-pointers=yes" cargo build --profile profiling --locked --bin koa
bin=${CARGO_TARGET_DIR:-target}/profiling/koa
out=${CARGO_TARGET_DIR:-target}/profile
mkdir -p "$out"

case $tool in
  flamegraph)
    if [[ $has_args -eq 0 ]]; then set -- -c "$default_script"; fi
    flamegraph -o "$out/flamegraph.svg" -- "$bin" "$@"
    echo "wrote $out/flamegraph.svg"
    ;;
  samply)
    if [[ $has_args -eq 0 ]]; then
      samply record --save-only -o "$out/samply.json.gz" -- python3 scripts/bench-speed.py "$bin"
    else
      samply record --save-only -o "$out/samply.json.gz" -- "$bin" "$@"
    fi
    echo "wrote $out/samply.json.gz; view with: samply load $out/samply.json.gz"
    ;;
  heaptrack)
    heaptrack --record-only -o "$out/heaptrack" "$bin" "$@"
    heaptrack_print "$out/heaptrack.zst" | head -60
    ;;
  cachegrind)
    valgrind --tool=cachegrind --cache-sim=yes --cachegrind-out-file="$out/cachegrind.out" "$bin" "$@"
    cg_annotate "$out/cachegrind.out" | head -40
    ;;
  strace) strace -f -c -o "$out/strace.txt" "$bin" "$@" && cat "$out/strace.txt" ;;
  *) usage ;;
esac
