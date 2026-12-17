#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

target=${TARGET:-$(rustc -vV | sed -n 's/^host: //p')}
case $target in
  *-linux-gnu) rustflags='-C target-feature=+crt-static -C relocation-model=static -C link-arg=-no-pie' ;;
  *) rustflags='' ;;
esac

if ! cargo pgo --version >/dev/null 2>&1; then
  cargo install cargo-pgo --version 0.3.0
fi

# The profiling runtime does not link against static glibc, so the
# instrumented build stays dynamic; the optimized build gets the static flags.
env -u RUSTFLAGS cargo pgo build -- --target "$target" --bin koa --locked

dir=${CARGO_TARGET_DIR:-$PWD/target}
koa=$dir/"$target"/release/koa
export LLVM_PROFILE_FILE=$dir/pgo-profiles/koa_%m_%p.profraw

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
seq 1 200000 >"$work/lines.txt"
mkdir "$work/files" "$work/txt"
(cd "$work/files" && seq 1 20000 | xargs touch)
for f in a b c; do seq 1 100 >"$work/txt/$f.txt"; done

run() { (cd "$work" && "$koa" -c "$1" >/dev/null); }
for _ in $(seq 1 300); do
  run true
  run 'echo hi'
  run /bin/true
done
for _ in $(seq 1 30); do
  run 'x=0; for i in $(seq 1 2000); do x=$((x+i)); done; echo $x'
  run 'for f in txt/*.txt; do wc -l "$f" >/dev/null; done; echo ok'
  run 'cd files; ls | where kind == file | sort-by name | first 1'
  run 'cat lines.txt | last 1'
  run 'cat lines.txt | grep 99999 | first 1'
  run 'cat lines.txt | grep -c 7'
  run 's=; for i in $(seq 1 2000); do s="${s}x"; t=${s%x}; case $i in *7) :;; esac; done; echo ${#s}'
  run 'f(){ return 0; }; for i in $(seq 1 2000); do f $i; [ $i -gt 0 ]; done'
done

python3 - "$koa" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], "--rpc"], stdin=subprocess.PIPE,
                     stdout=subprocess.PIPE, text=True)
def send(obj):
    p.stdin.write(json.dumps(obj) + "\n")
    p.stdin.flush()
for _ in range(3):
    send({"id": 0, "method": "session.create", "params": {}})
    sid = json.loads(p.stdout.readline())["result"]["session_id"]
    for i in range(1, 201):
        send({"id": i, "method": "exec",
              "params": {"session_id": sid, "command": "echo hi"}})
        while True:
            line = p.stdout.readline()
            if not line:
                sys.exit("rpc closed")
            m = json.loads(line)
            if m.get("id") == i and (m.get("event") == "completed"
                                     or "error" in m or "result" in m):
                break
p.stdin.close()
p.wait()
PY

python3 scripts/verify-posix.py "$koa" || true

RUSTFLAGS=$rustflags cargo pgo optimize -- --target "$target" --bin koa --locked