#### options set -e
(set -e; false; echo after); echo rc=$?
(set -e; true; echo after); echo rc=$?
(set -e; false || echo recovered; echo after); echo rc=$?
(set -e; false && echo x; echo after); echo rc=$?
(set -e; true && false; echo after); echo rc=$?
(set -e; false || false; echo after); echo rc=$?
(set -e; true && true; echo after); echo rc=$?
(set -e; ! false; echo after); echo rc=$?
(set -e; ! true; echo after); echo rc=$?
(set -e; ! true && echo a; echo after); echo rc=$?
(set -e; false | true; echo after); echo rc=$?
(set -e; true | false; echo after); echo rc=$?
(set -e; set +e; false; echo after); echo rc=$?
(set +e; false; echo after); echo rc=$?
(set -e; false; set +e; echo after); echo rc=$?
(set -e; sh -c 'exit 3'; echo after); echo rc=$?
(set -e; sh -c 'exit 3'); echo rc=$?
(set -e; echo a; false; echo b; false; echo c); echo rc=$?
(set -e; cat nonexistent; echo after); echo rc=$?
(set -e; x=1; echo $x); echo rc=$?
(set -e
false
echo after); echo rc=$?
(set -e
true
echo after); echo rc=$?
(set -e; echo a &
wait; echo after); echo rc=$?
(set -o errexit; false; echo after); echo rc=$?
(set -o errexit; set +o errexit; false; echo after); echo rc=$?
(set -e; if true; then false; echo in; fi; echo after); echo rc=$?
(set -e
if true; then false; echo in; fi
echo after); echo rc=$?
(set -e
for i in 1 2; do false; echo in; done
echo after); echo rc=$?
(set -e
(false; echo in)
echo after); echo rc=$?
(set -e
f() { false; echo in; }
f
echo after); echo rc=$?
(set -e
false || true
echo after); echo rc=$?
(set -e
while false; do :; done
echo after); echo rc=$?

#### options set -o pipefail
(set -o pipefail; false | true; echo $?); echo rc=$?
(set -o pipefail; true | false | true; echo $?); echo rc=$?
(set -o pipefail; sh -c 'exit 3' | sh -c 'exit 2' | true; echo $?); echo rc=$?
(set -o pipefail; sh -c 'exit 3' | sh -c 'exit 2' | sh -c 'exit 0'; echo $?); echo rc=$?
(set -o pipefail; true | true; echo $?); echo rc=$?
(false | true; echo $?); echo rc=$?
(set -o pipefail; set +o pipefail; false | true; echo $?); echo rc=$?
(set -o pipefail; false | cat; echo $?); echo rc=$?
(set -o pipefail; echo a | false; echo $?); echo rc=$?
(set -o pipefail; echo a | false | echo b; echo $?); echo rc=$?
(set -o pipefail; ! false | true; echo $?); echo rc=$?
(set -o pipefail; ! true | true; echo $?); echo rc=$?
(set -o pipefail; false | true && echo ok || echo failed); echo rc=$?
(set -eo pipefail; false | true; echo after); echo rc=$?
(set -e -o pipefail; false | true; echo after); echo rc=$?
(set -e; set -o pipefail; true | false; echo after); echo rc=$?
(set -o pipefail; cat nonexistent | cat; echo $?); echo rc=$?

#### options PIPESTATUS
(false | true; echo $PIPESTATUS); echo rc=$?
(true | false; echo $PIPESTATUS); echo rc=$?
(sh -c 'exit 3' | sh -c 'exit 2' | true; echo $PIPESTATUS); echo rc=$?
(false; echo $PIPESTATUS); echo rc=$?
(true; echo $PIPESTATUS); echo rc=$?
(echo a | cat | cat; echo $PIPESTATUS); echo rc=$?
(sh -c 'exit 4'; echo $PIPESTATUS); echo rc=$?
(false | true; true; echo $PIPESTATUS); echo rc=$?
(! false | true; echo $PIPESTATUS); echo rc=$?
(set -o pipefail; false | true; echo $PIPESTATUS); echo rc=$?
(cat nonexistent | cat; echo $PIPESTATUS); echo rc=$?
(echo a | sh -c 'exit 5'; echo $PIPESTATUS); echo rc=$?
(false | true; bash -c 'echo [$PIPESTATUS]'); echo rc=$?
(false | true; sh -c 'env | grep -c PIPESTATUS'); echo rc=$?
(sh -c 'exit 3' | true; PIPESTATUS_PROBE=1 bash -c 'echo [$PIPESTATUS]'); echo rc=$?

#### options set flag combinations
(set -euo pipefail; echo hi); echo rc=$?
(set -eu; echo hi); echo rc=$?
(set -uf; echo hi); echo rc=$?
(set -e -u; echo hi); echo rc=$?
(set -eu -o pipefail; echo hi); echo rc=$?
(set -o errexit -o pipefail; false | true; echo after); echo rc=$?
(set -euo pipefail; false | true; echo after); echo rc=$?
(set -euo pipefail; true | false; echo after); echo rc=$?
(set -euo pipefail; set +eu +o pipefail; false | true; echo after); echo rc=$?
(set -e -Z; echo $?; false; echo after); echo rc=$?
(set -Z; echo $?); echo rc=$?
(set -o nonsuch; echo $?); echo rc=$?
(set -o nonsuch; echo $?; false; echo after); echo rc=$?
(set -o errexit -o nonsuch; echo $?; false; echo after); echo rc=$?
(set -e -o nonsuch; false; echo after); echo rc=$?
(set -- ; echo "$@" "" x); echo rc=$?
(set -ex; echo hi); echo rc=$?
(set -x; echo hi); echo rc=$?
(set -euxo pipefail; false | true; echo after); echo rc=$?
(set -o posix; echo hi); echo rc=$?
(set -euo pipefail; false; echo after); echo rc=$?
(set -u; echo $NOPE; echo after); echo rc=$?
(set -u; echo ${NOPE:-d}); echo rc=$?
(set -u; echo ${NOPE:-d}; echo $NOPE; echo after); echo rc=$?
(set -eu; echo "$@" x); echo rc=$?
(set -u; v=1; echo ${v:-d} ${v-d}); echo rc=$?
(set -o allexport; echo hi; echo $?); echo rc=$?

#### options set -u
(set -u; echo a; echo $x; echo b); echo rc=$?
(set -u; echo $x; echo after); echo rc=$?
(set -u; echo "$x"; echo after); echo rc=$?
(set -u; echo ok; echo $@ $* $?; echo after); echo rc=$?
(set -u; false && echo $x; echo after); echo rc=$?
(set -u; true || echo $x; echo after); echo rc=$?
(set -u; x=$y; echo after); echo rc=$?
(set -u; x=1; echo $x); echo rc=$?
(set -u; x=1; unset x; echo $x; echo after); echo rc=$?
(set -u; export X=1; echo $X); echo rc=$?
(set -u; echo $x || echo y; echo after); echo rc=$?
(set -u; set +u; echo $x ok); echo rc=$?
(set -u; set +o nounset; echo $x ok); echo rc=$?
(set -o nounset; echo $x; echo after); echo rc=$?
(set -u; cat $x </dev/null; echo after); echo rc=$?
(set -u; echo a > $x; echo after); echo rc=$?
(set -u; echo $HOME > /dev/null; echo ok); echo rc=$?
(set -eu; echo $x; echo after); echo rc=$?
(set -u; echo $x | cat; echo after); echo rc=$?
(set -u; case ~ in /*) echo abs;; esac; echo after); echo rc=$?

#### options negation
(! true; echo $?); echo rc=$?
(! false; echo $?); echo rc=$?
(! sh -c 'exit 3'; echo $?); echo rc=$?
(! echo ok; echo $?); echo rc=$?
(! true && echo yes || echo no); echo rc=$?
(! false && echo yes || echo no); echo rc=$?
(! true | false; echo $?); echo rc=$?
(! false | true; echo $?); echo rc=$?
(! nonexistent-command-xyz; echo $?); echo rc=$?
(! cat nonexistent; echo $?); echo rc=$?
(!true; echo $?); echo rc=$?
(echo a ! b); echo rc=$?
(echo !); echo rc=$?
(false; ! true; echo $?); echo rc=$?
(! true; ! false; echo $?); echo rc=$?
(! cd /; echo $?); echo rc=$?
(! cd /nonexistent-dir-xyz 2>/dev/null; echo $?); echo rc=$?
(! export NEGATED=1; echo $?); echo rc=$?
(! unset NEGATED; echo $?); echo rc=$?
(set -e; ! cd /nonexistent-dir-xyz 2>/dev/null; echo after); echo rc=$?
(! ! false; echo $?); echo rc=$?
(! ! true; echo $?); echo rc=$?
(! ! ! true; echo $?); echo rc=$?
(! ! ! false; echo $?); echo rc=$?
(set -e; ! ! false; echo after); echo rc=$?
(set -e; ! ! true; echo after); echo rc=$?

#### options set -f
touch a.txt b.txt c.log; mkdir sub; touch sub/in.txt
(set -f; printf '[%s]' *.txt); echo rc=$?
(set -f; printf '[%s]' *); echo rc=$?
(set -f; set +f; printf '[%s]' *.txt); echo rc=$?
(set -o noglob; printf '[%s]' *.txt); echo rc=$?
(set -o noglob; set +o noglob; printf '[%s]' *.txt); echo rc=$?
(set -f; printf '[%s]' "*.txt"); echo rc=$?
(set -f; printf '[%s]' ?.txt [ab].txt a.{txt,log}); echo rc=$?
(set -f; echo *.txt > out; sh -c 'cat out'); echo rc=$?
(set -f; printf '[%s]' *.txt; set +f; printf '[%s]' *.txt); echo rc=$?
(set +f; printf '[%s]' *.txt); echo rc=$?
(set -f; printf '[%s]' sub/*); echo rc=$?
(printf '[%s]' *.txt); echo rc=$?
(set -ef; printf '[%s]' *.txt; false; echo after); echo rc=$?
(set -fe; printf '[%s]' *.txt; false; echo after); echo rc=$?
(set -f; echo hi > x*.out; printf '[%s]' *.out); echo rc=$?

#### options stdin script set -e / if true; then false; echo in; fi / echo after
## stdin
set -e
if true; then false; echo in; fi
echo after

#### options stdin script set -e / false / echo after
## stdin
set -e
false
echo after

#### options stdin script set -e / true / if true; then echo in; fi / echo after
## stdin
set -e
true
if true; then echo in; fi
echo after

#### options stdin script set -e / set +e / false / if true; then echo in; fi / echo a
## stdin
set -e
set +e
false
if true; then echo in; fi
echo after

#### options stdin script set -e / false || true / if true; then echo in; fi / echo af
## stdin
set -e
false || true
if true; then echo in; fi
echo after

#### options stdin script set -e / false && true / echo after
## stdin
set -e
false && true
echo after

#### options stdin script set -e / export x=$(false; echo hi) / echo after $x
## stdin
set -e
export x=$(false; echo hi)
echo after $x

#### options stdin script set -o pipefail / for i in 1; do false | true; echo $?; done
## stdin
set -o pipefail
for i in 1; do false | true; echo $?; done

#### options stdin script set -o pipefail / false | true / echo $?
## stdin
set -o pipefail
false | true
echo $?

#### options stdin script set -eo pipefail / false | true / echo after
## stdin
set -eo pipefail
false | true
echo after

#### options stdin script set -eo pipefail / for i in 1; do true | false; echo in; don
## stdin
set -eo pipefail
for i in 1; do true | false; echo in; done
echo after

#### options stdin script set -f / for i in *.txt; do echo $i; done
## stdin
set -f
for i in *.txt; do echo $i; done

#### options stdin script set -f / set +f / for i in *.txt; do echo $i; done
## stdin
set -f
set +f
for i in *.txt; do echo $i; done

#### options stdin script set -e / exit 3
## stdin
set -e
exit 3

#### options stdin script set -e / sh -c 'exit 7' / echo after
## stdin
set -e
sh -c 'exit 7'
echo after

#### options bare negation 1
## koa-divergence: a bare `!` with no command is a parse error in koa
(!; echo next); echo rc=$?

#### options bare negation 2
## koa-divergence: a bare `!` with no command is a parse error in koa
(!; echo $?); echo rc=$?

#### options bare negation 3
## koa-divergence: a bare `!` with no command is a parse error in koa
(! !; echo $?); echo rc=$?

#### options bare negation 4
## koa-divergence: a bare `!` with no command is a parse error in koa
(!
echo after $?); echo rc=$?

#### options bare negation 5
## koa-divergence: a bare `!` with no command is a parse error in koa
(false; !; echo $?); echo rc=$?

#### options bare negation 6
## koa-divergence: a bare `!` with no command is a parse error in koa
(set -e; !; echo after); echo rc=$?

#### options negation and errexit with builtins that fail
printf '' > a.txt; printf '' > b.txt
(set -e; ! cat nope; echo survived); echo rc=$?
(! echo ok); echo rc=$?
(set -f; echo *.txt); echo rc=$?
(set +C; echo hi); echo rc=$?
(set +o noclobber; echo hi); echo rc=$?
