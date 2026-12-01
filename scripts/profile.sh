#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
  cat >&2 <<'EOF'
usage:
  scripts/profile.sh samply [-- <koa args>]
  scripts/profile.sh flamegraph [-- <koa args>]
  scripts/profile.sh pgo
  scripts/profile.sh heaptrack|cachegrind|strace -- <koa args>

If no `-- <koa args>` are supplied to `samply` or `flamegraph`, profiles Koa's
tight-loop and RecordBatch benchmark workloads from scripts/bench-speed.py.
EOF
  exit 2
}

[[ $# -ge 1 ]] || usage
tool=$1
shift

target_dir="${CARGO_TARGET_DIR:-target}"
out="${target_dir}/profile"
mkdir -p "$out"

if [[ $tool == "pgo" ]]; then
  command -v cargo-pgo >/dev/null || {
    echo "install cargo-pgo first: cargo install cargo-pgo" >&2
    exit 1
  }
  cargo pgo build -- --locked --bin koa
  pgo_bin=$(find "${target_dir}" -path '*/release/koa' -type f | head -n 1)
  python3 scripts/bench-speed.py "$pgo_bin"
  if [[ -x scripts/equivalence.sh ]]; then
    ./scripts/equivalence.sh "$pgo_bin" || true
  fi
  cargo pgo optimize -- --locked --bin koa
  echo "built PGO-optimized koa binary"
  exit 0
fi

has_args=0
if [[ $# -ge 2 && $1 == "--" ]]; then
  shift
  has_args=1
elif [[ $# -ne 0 ]]; then
  usage
fi

default_bench_script='i=0; s=0; while [ $i -lt 20000 ]; do s=$((s + i)); i=$((i + 1)); done; ls /usr/bin | where size > 0 | sort-by size | first 20 | count'

export RUSTFLAGS="${RUSTFLAGS:-} -C force-frame-pointers=yes"
cargo build --profile profiling --locked --bin koa
bin="${target_dir}/profiling/koa"

case $tool in
  samply)
    if [[ $has_args -eq 1 ]]; then
      samply record --save-only -o "$out/samply.json.gz" -- "$bin" "$@"
    else
      samply record --save-only -o "$out/samply.json.gz" -- python3 scripts/bench-speed.py "$bin"
    fi
    echo "wrote $out/samply.json.gz; view with: samply load $out/samply.json.gz"
    ;;
  flamegraph)
    if [[ $has_args -eq 1 ]]; then
      cargo flamegraph --profile profiling -F 997 --bin koa -o "$out/flamegraph.svg" -- "$@"
    else
      cargo flamegraph --profile profiling -F 997 --bin koa -o "$out/flamegraph.svg" -- -c "$default_bench_script"
    fi
    echo "wrote $out/flamegraph.svg"
    ;;
  heaptrack)
    [[ $has_args -eq 1 ]] || usage
    heaptrack --record-only -o "$out/heaptrack" "$bin" "$@"
    heaptrack_print "$out/heaptrack.zst" | head -60
    ;;
  cachegrind)
    [[ $has_args -eq 1 ]] || usage
    valgrind --tool=cachegrind --cache-sim=yes --cachegrind-out-file="$out/cachegrind.out" "$bin" "$@"
    cg_annotate "$out/cachegrind.out" | head -40
    ;;
  strace)
    [[ $has_args -eq 1 ]] || usage
    strace -f -c -o "$out/strace.txt" "$bin" "$@" && cat "$out/strace.txt"
    ;;
  *) usage ;;
esac
