#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

printf '\n== hard constraints\n'
bad=0
fail() { printf 'FAIL %s\n' "$*" >&2; bad=1; }
exec_allow=(
  "crates/shell-core/tests/unit/sys/test_eval.rs:#!/bin/sh"
)
while IFS= read -r hit; do
  file=${hit%%:*}
  text=${hit#*:*:}
  allowed=0
  for a in "${exec_allow[@]}"; do
    if [[ "$file" == "${a%%:*}" && "$text" == *"${a#*:}"* ]]; then
      allowed=1
      break
    fi
  done
  if ((allowed)); then
    continue
  fi
  fail "implicit shell exec at $hit; spawn the program directly instead of forking a shell, or allowlist the exact file:pattern in exec_allow when it is user-facing hint text"
done < <(grep -rn -F -e /bin/bash -e /bin/sh -e '"bash"' -e '"sh"' crates/*/src || true)

root_allow=" .config .github .gitignore .omp AGENTS.md Cargo.lock Cargo.toml LICENSE PKGBUILD README.md clippy.toml crates deny.toml docs proofs rust-toolchain.toml scripts "
while IFS= read -r entry; do
  [[ "$root_allow" == *" $entry "* ]] || fail "unexpected tracked entry at the repository root: $entry; move it under a directory or add it to root_allow with the tool that reads it"
done < <(git ls-files | cut -d/ -f1 | sort -u)

while IFS= read -r hit; do
  fail "lint suppression at $hit; delete the attribute and restructure the code so the lint cannot fire - the only suppression allowed is #[expect(clippy::disallowed_methods, reason = \"...\")]"
done < <(find crates -name '*.rs' -print0 | xargs -0 perl -0777 -ne '
  while (/#!?\[(?:allow|expect)\((.*?)\)\]/sg) {
    my $body = $1;
    next if $body =~ /\A\s*clippy::disallowed_methods,\s*reason\s*=\s*"[^"]+",?\s*\z/;
    my $line = 1 + substr($_, 0, $-[0]) =~ tr/\n//;
    (my $head = $&) =~ s/\n.*//s;
    print "$ARGV:$line:$head\n";
  }
  close ARGV if eof;
' || true)

while IFS= read -r hit; do
  fail "process-global environment or time-zone mutation at $hit; the environment and TZ belong to the session and are passed per spawn - clippy cannot see raw extern declarations, so this check bans the names outright"
done < <(grep -rnwE -e setenv -e unsetenv -e putenv -e clearenv -e tzset crates/*/src || true)

while IFS= read -r hit; do
  fail "test code in a production file at $hit; put it in crates/<crate>/tests/unit/ and point to it with #[cfg(test)] #[path = \"...\"] mod tests;"
done < <(
  grep -rnE '#\[test\]|cfg!\(test\)|cfg\((any|all|not)\(.*\btest\b' crates/*/src || true
  grep -rn -A1 --no-group-separator '^ *#\[cfg(test)\]' crates/*/src | grep -vE '#\[cfg\(test\)\]$|-#\[path = "(\.\./)+tests/unit/[a-z_/]+\.rs"\]$' || true
)

unsafe_allow=(
  crates/shell-builtins/src/builtins/wait.rs
  crates/shell-cli/src/surface.rs
  crates/shell-core/src/policy/landlock.rs
  crates/shell-core/tests/unit/policy/landlock.rs
  crates/shell-core/src/state/session.rs
  crates/shell-core/src/sys/exec.rs
  crates/shell-core/src/sys/fs_util.rs
  crates/shell-core/src/sys/job_signals.rs
)
while IFS= read -r f; do
  listed=0
  for a in "${unsafe_allow[@]}"; do
    if [[ "$a" == "$f" ]]; then
      listed=1
      break
    fi
  done
  if ((listed)); then
    continue
  fi
  fail "new unsafe in $f; unsafe is frozen to the allowlist in scripts/hard-constraints.sh - move the raw call into an allowlisted file or remove it"
done < <(grep -rlw unsafe crates --include='*.rs' || true)

while IFS= read -r hit; do
  fail "banned dependency in Cargo.lock: $hit; tokio/rusqlite/tree-sitter/thiserror were removed on purpose - drop it from the Cargo.toml that needs it and run cargo check to refresh the lock"
done < <(grep -E '^name = "(tokio|rusqlite|tree-sitter|thiserror)' Cargo.lock || true)

metadata=$(cargo metadata --no-deps --format-version 1 --offline)
dep_check() {
  local pkg=$1 want got
  want=$(printf '%s\n' "${@:2}" | sort)
  got=$(jq -r --arg p "$pkg" '.packages[] | select(.name == $p) | .dependencies[] | select(.kind == null) | .name' <<<"$metadata" | sort -u)
  if [[ "$got" != "$want" ]]; then
    fail "$pkg direct deps drifted: want [${want//$'\n'/ }] got [${got//$'\n'/ }]; core crates stay lean - drop the added dependency or move it to a non-core crate"
  fi
}
dep_check shell-syntax serde
dep_check shell-core memchr nix regex-automata rustc-hash serde serde_json shell-syntax unicode-width

layers=(shell-syntax shell-core shell-builtins shell-rpc shell-cli)
workspace=$(jq -r '.packages[].name' <<<"$metadata" | sort)
[[ "$workspace" == "$(printf '%s\n' "${layers[@]}" | sort)" ]] ||
  fail "workspace crates [${workspace//$'\n'/ }] differ from the layer list in scripts/hard-constraints.sh; add the new crate to layers at the position of the crates it may depend on"
for i in "${!layers[@]}"; do
  later=$(printf '%s\n' "${layers[@]:i}")
  while IFS= read -r dep; do
    fail "${layers[i]} depends on $dep, which is not before it in the layer list (dev-dependencies may point up, only normal dependencies are checked); invert the dependency (move the shared type down to the lower crate) instead of reordering the list"
  done < <(jq -r --arg p "${layers[i]}" '.packages[] | select(.name == $p) | .dependencies[] | select(.kind == null and (.name | startswith("shell-"))) | .name' <<<"$metadata" | grep -Fxf <(printf '%s\n' "${later}") || true)
done

if ((bad)); then
  exit 1
fi
printf 'ok\n'
