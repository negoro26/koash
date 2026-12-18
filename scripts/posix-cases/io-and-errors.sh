#### redirect-append-and-overwrite
printf 'one\n' > append-file.txt
printf 'two\n' >> append-file.txt
cat append-file.txt

#### redirect-overwrite-drops-previous
printf 'old-content\n' > overwrite-file.txt
printf 'new-content\n' > overwrite-file.txt
cat overwrite-file.txt

#### redirect-stdin-while-loop
printf 'alpha\nbeta\n' > stdin-src.txt
while IFS= read -r line; do
  printf 'got:%s\n' "$line"
done < stdin-src.txt

#### redirect-stderr-to-file
noisy() { printf 'warning-text\n' >&2; }
noisy 2> err-capture.txt
printf 'rc:%d\n' "$?"
cat err-capture.txt

#### redirect-merge-stderr-into-stdout
noisy() { printf 'err-line\n' >&2; }
printf 'out-line\n'
noisy 2>&1

#### redirect-write-to-stderr
printf 'to-stdout\n'
printf 'to-stderr\n' >&2
printf 'tail-line\n'

#### redirect-both-streams-to-file
{ printf 'first\n'; printf 'second\n' >&2; } &> merged.txt
cat merged.txt

#### redirect-suppress-stderr-devnull
noisy() { printf 'hidden\n' >&2; }
noisy 2>/dev/null
printf 'rc:%d\n' "$?"
printf 'stderr-suppressed\n'

#### redirect-order-swapped
printf 'a\n' > order1.txt 2>&1
printf 'b\n' 2>&1 > order2.txt
cat order1.txt
cat order2.txt

#### exec-fd3-write
exec 3> fd3-out.txt
printf 'via-fd3\n' >&3
exec 3>&-
cat fd3-out.txt

#### exec-fd3-read
printf 'r1\nr2\n' > fd3-src.txt
exec 3< fd3-src.txt
IFS= read -r first <&3
IFS= read -r second <&3
printf '%s-%s\n' "$first" "$second"
exec 3<&-

#### redirect-group-braces
{ printf 'group-line-1\n'; printf 'group-line-2\n'; } > group-out.txt
cat group-out.txt

#### redirect-for-loop
for item in red green blue; do
  printf 'item:%s\n' "$item"
done > colors.txt
cat colors.txt

#### redirect-function-call
show_fn() { printf 'inside-function\n'; }
show_fn > function-out.txt
cat function-out.txt

#### heredoc-expands-variables
greeting=world
cat <<EOF
hello $greeting
plain second line
EOF

#### heredoc-quoted-delimiter-literal
cat <<'RAW'
literal $who stays
substitution $(echo no) stays
backtick `echo no` stays
RAW

#### heredoc-dash-strips-tabs
cat <<-END
	indented-one
	indented-two
flush-left
	END

#### heredoc-write-to-file
marker=inside-value
cat > written.txt <<EOF
value:$marker
EOF
cat written.txt

#### heredoc-two-separate-commands
cat <<'A'
first heredoc stays literal
A
cat <<B
second heredoc gets $((2 + 3))
B

#### heredoc-inside-command-substitution
printf 'wrapped:[%s]\n' "$(cat <<'INNER'
inner body
INNER
)"

#### herestring-feed-while-loop
while IFS= read -r line; do
  printf 'hs:%s\n' "$line"
done <<< "one
two"

#### herestring-read-single-variable
IFS= read -r only <<< "single value"
printf 'only:[%s]\n' "$only"

#### substitution-captures-output
name=$(printf 'koa')
printf 'hello %s\n' "$name"

#### substitution-nested
printf 'nested:%s\n' "$(printf 'inner:%s' "$(printf 'deep')")"

#### substitution-backticks
legacy=`printf 'backtick-style'`
printf 'old:%s\n' "$legacy"

#### substitution-strips-trailing-newlines
x=$(printf 'a\n\n\n')
printf 'len:%d val:[%s]\n' "${#x}" "$x"

#### substitution-keeps-inner-newlines
y=$(printf ' first\nlast \n')
printf 'bracketed:[%s]\n' "$y"

#### substitution-failure-status
$(false)
printf 'rc:%d\n' "$?"

#### substitution-nonzero-exit
grabbed=$(exit 7)
printf 'rc:%d val:[%s]\n' "$?" "$grabbed"

#### substitution-multiple-assignments
a=$(printf A) b=$(printf B)
printf 'pair:%s%s\n' "$a" "$b"

#### pipeline-builtin-read-loop
printf 'pear\napple\ncherry\n' | while IFS= read -r fruit; do
  printf 'seen:%s\n' "$fruit"
done

#### pipeline-external-sort
printf 'banana\napple\ncherry\n' | sort | while IFS= read -r fruit; do
  printf 'ordered:%s\n' "$fruit"
done

#### pipeline-redirect-to-file
printf 'p1\np2\n' | cat > pipe-file.txt
cat pipe-file.txt

#### pipeline-loop-variable-not-visible
printf 'v1\n' > pipe-src.txt
cat pipe-src.txt | while IFS= read -r line; do
  loop_var="$line"
done
printf 'loop_var:[%s]\n' "${loop_var:-unset}"

#### pipeline-exit-status-zero
printf 'data\n' | cat
printf 'rc:%d\n' "$?"

#### pipeline-stderr-in-subshell
printf 'main-stream\n' | ( printf 'side-note\n' >&2; cat )
printf 'rc:%d\n' "$?"

#### pipestatus-three-segments
printf 'x\n' | false | true
printf '%s\n' "${PIPESTATUS[*]}"

#### pipestatus-external-failure
( exit 3 ) | cat
printf '%s\n' "${PIPESTATUS[*]}"

#### pipestatus-replaced-by-next-command
false | false
saved="${PIPESTATUS[*]}"
true
printf 'first:[%s] second:[%s]\n' "$saved" "${PIPESTATUS[*]}"

#### errexit-kills-inside-function
set -e
boom() {
  printf 'before-boom\n'
  false
  printf 'after-boom\n'
}
boom
printf 'unreachable\n'

#### errexit-ignored-in-if-condition
set -e
if false; then
  printf 'branch-taken\n'
fi
printf 'after-if\n'

#### errexit-ignored-in-and-list
set -e
false && printf 'right-side\n'
printf 'alive-after-and-list\n'

#### errexit-recovered-with-or-true
set -e
risky() { false; }
risky || true
printf 'recovered\n'
risky || printf 'fallback-ran\n'
printf 'finished\n'

#### errexit-pipeline-left-failure-ok
set -e
false | true
printf 'pipeline-left-failed-but-ok\n'

#### errexit-cmdsub-assignment-with-or
set -e
val=$(false) || printf 'caught-failure\n'
printf 'val:[%s]\n' "$val"

#### errexit-subshell-exits-parent
set -e
printf 'before-subshell\n'
(
  false
  printf 'inner-unreachable\n'
)
printf 'outer-unreachable\n'

#### errexit-pipefail-combined
set -euo pipefail
printf 'good-line\n' | cat
printf 'after-good-pipeline\n'
false | cat
printf 'never-reached\n'

#### setu-default-expansion
set -u
printf 'default:[%s]\n' "${missing_var:-fallback}"
printf 'first-arg:[%s]\n' "${1:-no-arguments}"
printf 'survived-set-u\n'

#### setu-unbound-variable-dies
set -u
printf 'start\n'
printf 'value:[%s]\n' "$never_defined_var"
printf 'unreachable\n'

#### pipefail-status-visible
set -o pipefail
printf 'x\n' | false
printf 'rc:%d\n' "$?"
printf 'still-running\n'

#### pipefail-success-chain
set -o pipefail
printf 'a\nb\n' | cat | cat
printf 'rc:%d\n' "$?"

#### trap-exit-on-normal-exit
trap 'printf "trap-cleanup\n"' EXIT
printf 'body-line\n'
printf 'exit-status:%d\n' "$?"

#### trap-exit-sees-exit-status
trap 'printf "trap-saw-status:%d\n" "$?"' EXIT
printf 'body-line\n'
exit 7

#### trap-exit-after-failing-command
trap 'printf "cleanup-ran\n"' EXIT
false
printf 'rc-after-false:%d\n' "$?"

#### trap-exit-with-errexit
set -e
trap 'printf "finalizing\n"' EXIT
printf 'working\n'
false
printf 'never\n'

#### exit-in-function-stops-shell
worker() {
  printf 'in-worker\n'
  exit 5
  printf 'unreachable\n'
}
printf 'start\n'
worker
printf 'after-worker\n'

#### exit-in-subshell-local
printf 'start\n'
(
  printf 'in-subshell\n'
  exit 6
)
printf 'subshell-status:%d\n' "$?"

#### exit-in-command-substitution
grabbed=$(exit 8; printf 'unreachable\n')
printf 'status:%d val:[%s]\n' "$?" "$grabbed"

#### read-r-preserves-backslash
IFS= read -r raw <<< 'keep\nthis literal'
printf 'raw:[%s]\n' "$raw"

#### read-without-r-eats-backslash
IFS= read plain <<< 'eat\nthis backslash'
printf 'plain:[%s]\n' "$plain"

#### read-null-delimiter-full-file
printf 'seg1\nseg2\nno-final-newline' > nul-src.txt
IFS= read -r -d '' blob < nul-src.txt
status=$?
printf 'blob:[%s]\n' "$blob"
printf 'read-status:%d\n' "$status"

#### read-a-splits-array
read -r -a parts <<< "one two three"
printf 'count:%d middle:[%s]\n' "${#parts[@]}" "${parts[1]}"

#### read-ifs-empty-keeps-spaces
printf '  padded line  \n' > ws-src.txt
while IFS= read -r line; do
  printf '<%s>\n' "$line"
done < ws-src.txt

#### read-eof-status-empty-file
: > empty-src.txt
IFS= read -r first < empty-src.txt
printf 'eof-status:%d\n' "$?"

#### printf-basic-formats
printf '%s|%d|%5.2f\n' 'text' 42 3.14159
printf '[%5.2f]\n' 12.3456

#### printf-percent-b
printf '[%b]\n' 'tab\there'
printf '[%b]\n' 'hex\x41 and esc\\aped'

#### printf-format-reused
printf '%s\n' one two three
printf '%d-%d\n' 1 2 3 4
printf 'ab%c' X Y
printf '\n'

#### printf-v-assigns-variable
printf -v msg '%s=%d' 'answer' 42
printf 'msg:[%s]\n' "$msg"
printf -v num '%05.2f' 3.5
printf 'num:[%s]\n' "$num"

#### printf-width-and-padding
printf '[%3d][%-3d][%04d]\n' 7 7 42
printf '[%8s]\n' 'right'

#### printf-precision-beyond-the-formatter-limit
for f in '%.70000f' '%.70000e' '%.70000g' '%#.70000g' '%+.70000F'; do
  for v in 1 -0.5 1e22 0.000244140625; do
    printf "$f" "$v" | md5sum
  done
  printf "$f" 1 | wc -c
done

#### printf-literal-args
printf '%s %s\n' '*' '$HOME'
printf '%d\n' 007

#### echo-n-joins-lines
echo -n 'first-half'
echo ' second-half'

#### echo-e-expands-escapes
echo -e 'tab:\tsep\nsecond line\nend'

#### echo-quotes-and-empty
echo "double-quoted $((1 + 1))"
echo 'single-quoted $((1 + 1))'
echo
echo -n ''
printf 'after-empty-echo\n'

#### test-string-comparisons
if [ "abc" = "abc" ]; then printf 'equal-strings\n'; fi
if [ "abc" != "abd" ]; then printf 'different-strings\n'; fi
if [ "" = "" ]; then printf 'empty-strings-equal\n'; fi

#### test-integer-comparisons
if [ 5 -gt 3 ]; then printf 'five-gt-three\n'; fi
if [ 5 -eq 5 ]; then printf 'five-eq-five\n'; fi
if [ 5 -lt 3 ]; then printf 'never\n'; else printf 'five-not-less\n'; fi

#### test-file-operations
printf 'content\n' > op-file.txt
: > op-empty.txt
rm -rf op-dir
mkdir op-dir
if [ -f op-file.txt ]; then printf 'is-file\n'; fi
if [ -d op-dir ]; then printf 'is-dir\n'; fi
if [ -s op-file.txt ]; then printf 'non-empty\n'; fi
if [ -s op-empty.txt ]; then printf 'never\n'; else printf 'empty-file\n'; fi
if [ -e op-file.txt ] && [ ! -e op-missing.txt ]; then printf 'existence-checked\n'; fi

#### test-builtin-form
printf 'tf\n' > test-builtin.txt
test -f test-builtin.txt && printf 'builtin-positive\n'
test ! -f test-builtin-missing.txt && printf 'builtin-negation\n'

#### test-and-or-chains
[ -n "x" ] && [ "y" = "y" ] && printf 'and-chain-works\n'
[ -n "" ] || printf 'or-chain-works\n'

#### bracket-glob-matching
word=hello-world
if [[ $word == hello* ]]; then printf 'prefix-glob\n'; fi
if [[ $word == *world ]]; then printf 'suffix-glob\n'; fi
if [[ $word == h*l*d ]]; then printf 'middle-glob\n'; fi

#### bracket-negated-pattern
word=hello
if [[ $word != bye* ]]; then printf 'pattern-miss\n'; fi
if [[ $word != hello* ]]; then printf 'never\n'; else printf 'negated-match\n'; fi

#### bracket-regex-rematch
logline=app2024.log
if [[ $logline =~ ^([a-z]+)([0-9]+)\.([a-z]+)$ ]]; then
  printf 'name:%s year:%s ext:%s\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}" "${BASH_REMATCH[3]}"
fi

#### bracket-regex-no-match
plain=abc
if [[ $plain =~ ^[0-9]+$ ]]; then
  printf 'matched\n'
else
  printf 'no-match\n'
fi
printf 'continued\n'

#### bracket-logical-operators
if [[ -n "set" && 3 -gt 2 ]]; then printf 'inside-and\n'; fi
if [[ "a" == "b" || "c" == "c" ]]; then printf 'inside-or\n'; fi
if [[ ! "x" == "y" ]]; then printf 'inside-not\n'; fi

#### bracket-lexicographic-order
if [[ apple < banana ]]; then printf 'lex-less\n'; fi
if [[ zebra > aardvark ]]; then printf 'lex-greater\n'; fi

#### bracket-file-conditions
printf 'x\n' > bracket-file.txt
if [[ -f bracket-file.txt && ! -d bracket-file.txt ]]; then printf 'bracket-file-check\n'; fi
if [[ -s bracket-file.txt ]]; then printf 'bracket-nonempty\n'; fi

#### source-loads-lib
cat > lib.sh <<'LIB'
GREETING=hello-from-lib
show_greeting() { printf '%s\n' "$GREETING"; }
LIB
source lib.sh
show_greeting
printf 'greeting:[%s]\n' "$GREETING"

#### source-missing-file-status
source definitely-missing-lib.sh
printf 'rc:%d\n' "$?"
printf 'survived\n'

#### eval-assignment-chain
eval 'x=21'
eval 'y=$((x * 2))'
printf 'y:%d\n' "$y"

#### eval-string-command
cmd='printf "expanded:%s\n" done'
eval "$cmd"

#### eval-built-loop
eval 'for i in 1 2 3; do printf "%d," "$i"; done'
printf '\n'