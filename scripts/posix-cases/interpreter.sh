#### interp flow: break and continue levels
for i in 1 2 3; do for j in a b; do [ $j = b ] && continue 2; echo $i$j; done; done
while true; do while true; do break 2; done; done; echo out

#### interp flow: until and while status
i=0; until [ $i -ge 3 ]; do i=$((i+1)); done; echo $i
while false; do :; done; echo $?
for x in; do :; done; echo $?

#### interp flow: case terminators
case a in a) echo A;& b) echo B;;& c) echo C;; *) echo star;; esac
case x in a) :;; esac; echo $?

#### interp flow: case pattern quoting
v='x*'; case xyz in $v) echo glob;; esac
case xyz in "$v") echo lit;; *) echo no;; esac
case Q in [[:upper:]]) echo up;; esac

#### interp flow: arithmetic loops
for (( i=0; i<3; i++ )); do echo c$i; done
for (( ; ; )); do break; done
(( 3 > 2 )) && echo big; (( 0 )); echo $?

#### interp flow: double bracket
[[ abc == a* ]] && echo m1
[[ abc == "a*" ]] || echo m2
[[ abc =~ ^a(.)c$ ]] && echo m3 ${BASH_REMATCH[1]}
[[ 5 -gt 3 && ( 1 -eq 1 || 2 -eq 3 ) ]] && echo m4
x=7; [[ x -eq 7 ]] && echo m5
[[ a < b ]] && echo m6
[[ -z '' && ! -n '' ]] && echo m7

#### interp flow: for over positional
set -- a 'b c'; for x; do echo "[$x]"; done; for x in "$@"; do echo "<$x>"; done

#### interp errexit: function failure
set -e
f() { false; echo in-f; }
f
echo no

#### interp errexit: condition and list
set -e
if false; then :; fi
false && true
! false
{ false && true; }
echo kept

#### interp errexit: function in or list
set -e
f() { false; echo in-f; }
f || echo handled
echo after

#### interp errexit: function ending in and list
set -e
g() { false && true; }
g
echo no

#### interp errexit: subshell in or list
set -e
(false; echo inner) || echo outer
echo end

#### interp errexit: subshell exit status
set -e
(exit 3)
echo no

#### interp errexit: command substitution
set -e
x=$(false)
echo no

#### interp errexit: double bracket and arithmetic
set -e
[[ a == a ]]
(( 1 ))
[[ a == b ]] || echo alt
(( 0 ))
echo no

#### interp errexit: loops and case
set -e
while false; do :; done
until true; do :; done
case x in y) :;; esac
for i in 1; do false || true; done
echo ok

#### interp errexit: pipeline
set -e
false | cat
echo piped
false | false
echo no

#### interp errexit: pipefail
set -eo pipefail
false | cat
echo no

#### interp errexit: negated
set -e
! true
echo kept
false
echo no

#### interp functions: arguments and return
f() { echo "$1 $#"; return 3; }
f a b; echo $?
f && echo no || echo or
! f; echo $?

#### interp functions: bare return keeps status
f() { return; }
false; f; echo $?
g() { true; return; }
false; g; echo $?

#### interp functions: redefinition and nesting
f() { echo one; }
f() { echo two; }
f
h() { k() { echo inner; }; k; }
h; k

#### interp functions: temporary assignment
a=1
f() { echo $a; }
a=9 f
echo $a

#### interp functions: subshell isolation
x=1
( x=2; echo $x )
echo $x
{ x=3; }
echo $x
(exit 4); echo $?
(f() { :; }); type f >/dev/null 2>&1; echo $?

#### interp functions: command substitution nesting
x=$(for i in 1 2 3; do echo $i; done)
echo "$x"
y=$(f() { echo inner; }; f)
echo $y
z=$( (echo a; echo b) | tr a-z A-Z )
echo $z
echo $(echo a; echo b)

#### interp functions: exit stops at subshell
f() { exit 4; echo no; }
(f); echo sub=$?
f
echo no

#### interp functions: command bypasses functions
echo() { builtin_missing; }
command echo plain
unset -f echo 2>/dev/null

#### interp functions: eval and source
eval 'a=1; b=2'
echo $a $b
eval
echo $?
f() { eval 'return 5'; echo no; }
f; echo $?
printf 'y=7\nf() { echo lib $1; }\n' > lib.sh
. ./lib.sh
f z; echo $y
set -- p q
source lib.sh a b
echo $1 $2

#### interp functions: pattern operators
x=abc.tar.gz
echo ${x%.*} ${x%%.*} ${x#*.} ${x##*.} ${x/./-} ${x//./-} ${x/#a/X} ${x/%gz/Z}
y=aaa; echo ${y//a/bb} ${y/a} ${y//a}
a=(1 2 3); echo ${a[@]/2/X}

#### interp functions: globs
touch a.txt b.txt .hid c.log
echo *.txt
echo [ab].txt
echo *
echo .h*
echo [[:alpha:]].log
echo nomatch*

#### interp stages: compound stages
{ echo a; echo b; } | { tr a-z A-Z; echo tail; }
for i in 1 2 3; do echo $i; done | tail -1
if true; then echo yes; fi | tr a-z A-Z

#### interp stages: an unbounded producer stops when the reader closes
yes | head -3 | { tr a-z A-Z; }

#### interp stages: a large stream is counted exactly
seq 1 300000 | { wc -l; }

#### interp stages: function stage
f() { echo f1; echo f2; }
f | tail -1
g() { echo "$@"; }
g 'a b' "c d" | tr a-z A-Z
FOO=bar g z | tr a-z A-Z

#### interp stages: stage state is private
a=1
{ a=2; echo $a; } | tr a-z A-Z
echo $a
f() { a=3; }
f | cat
echo $a

#### interp stages: heredoc inside stage
f() { tr a-z A-Z <<EOF
heredoc $1
EOF
}
f x | tr A-Z a-z
{ tr a-z A-Z <<EOF
brace
EOF
} | tr A-Z a-z

#### interp stages: errexit inside stage
set -e
f() { echo a; false; echo b; }
f | tr a-z A-Z
echo end

#### interp stages: pipestatus
{ exit 3; } | { exit 4; } | true
echo ${PIPESTATUS[@]}
f() { return 5; }
f | true; echo ${PIPESTATUS[0]}

#### interp stages: background jobs
{ sleep 0.1; echo bg-done; } &
wait
f() { echo bg-f; }
f &
wait $!
echo rc=$?

#### interp io: compound redirections
{ echo out; echo err >&2; } 2>/dev/null
{ echo a; echo b; } > o.txt; tr a-z A-Z < o.txt
for w in x y; do echo $w; done > o3.txt; tr a-z A-Z < o3.txt
f() { echo in-f; } > o4.txt; f; tr a-z A-Z < o4.txt

#### interp io: function redirections
f() { echo out; echo err >&2; }
f 2>/dev/null
f >/dev/null
f 2>&1 | tr a-z A-Z

#### interp io: exec descriptors
exec 3>out.txt
echo hi >&3
exec 3>&-
tr a-z A-Z < out.txt
exec 3< out.txt
tr a-z A-Z <&3
exec 3<&-

#### interp io: exit trap
trap 'echo trapped $?' EXIT
(trap 'echo inner' EXIT; echo body)
echo main
exit 3

#### interp io: exit trap sees failure
trap 'echo cleanup' EXIT
false
echo after

#### interp io: err trap
trap 'echo ERR $?' ERR
false
echo next
true
if false; then :; fi
false || true

#### interp io: exec replaces
( exec echo hi ); echo after
echo $(exec echo x) y
exec echo replaced
echo never

#### interp io: unset variable
set -u
echo start
echo ${nope:-d}
echo $nope
echo never

#### interp expansion: heredoc bodies expand unless the delimiter is quoted
who=world
/bin/cat <<EOF
hello $who
$((6))
EOF
/bin/cat <<'EOF'
hello $who
EOF
x=payload; /bin/cat <<< "$x"

#### interp expansion: command substitution strips newlines, sets status and keeps state private
x=$(/usr/bin/printf 'a\n b\n\n\n'); echo "[$x]"
y=$(exit 3); echo $?
echo $(echo one; echo two)
v=outer; echo $(v=inner); echo $v

#### interp expansion: arithmetic wraps at 64 bits and variables hold whole expressions
echo $((9223372036854775807+1)) $(((1<<62)*4))
for e in '2+3*4' '(2+3)*4' '2**3**2' '-2**2' '7%4+10/3' '1<<3|1' '5>3&&2>3||1' '1?2:3' '0x1F+017+2#101' 'n=3, n*2' 'i=1, i++ + ++i' '9223372036854775807+1'; do echo $((e)); done

#### interp expansion: arithmetic division by zero and recursion fail
(echo $((1/0))); echo rc=$?
(a=b; b=a; echo $((a))); echo rc=$?

#### interp expansion: parameter operators
e=; t=hello; m="it's"
printf '[%s]' "${e:-fallback}" "${e-fallback}" "${t:+alt}" "${#t}" "${t:1:3}" "${t: -2}" "${t^}" "${m@Q}"; echo
printf '[%s]' "${fresh:=made}" "$fresh"; echo
x=abc; echo ${x#a*} ${x##a*} ${x%c*} ${x/b/X}

#### interp expansion: arrays are real arrays
arr=(x 'y z' [5]=five)
printf '[%s]' "${arr[@]}" ${!arr[@]} "${arr[-1]}"; echo
