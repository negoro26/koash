#### builtins truth values and silence
(true); echo rc=$?
(false); echo rc=$?
(:); echo rc=$?
(: a b); echo rc=$?
(true a); echo rc=$?
(false a); echo rc=$?
(! false); echo rc=$?
(! true); echo rc=$?
(false || echo recovered); echo rc=$?
(true && echo yes); echo rc=$?
(false; echo after); echo rc=$?
(true; true; false; echo $?); echo rc=$?

#### builtins bracket file operators
printf 'content\n' > f.txt; : > empty.txt; mkdir d
([ -f f.txt ]); echo rc=$?
([ -f missing ]); echo rc=$?
([ -d d ]); echo rc=$?
([ -d f.txt ]); echo rc=$?
([ -s f.txt ]); echo rc=$?
([ -s empty.txt ]); echo rc=$?
([ -e f.txt ]); echo rc=$?
([ -e missing ]); echo rc=$?
([ ! -e missing ]); echo rc=$?
([ ! -f f.txt ]); echo rc=$?
([ -f f.txt -a -d d ]); echo rc=$?
([ -f missing -o -d d ]); echo rc=$?
([ -f missing -a -d d ]); echo rc=$?
(cd /; [ -d etc ] && [ -f etc/hostname ]); echo rc=$?

#### builtins bracket string and integer operators
(["a" = "a"]); echo rc=$?
(["a" = "b"]); echo rc=$?
(["a" != "b"]); echo rc=$?
([ 5 -gt 3 ]); echo rc=$?
([ 5 -lt 3 ]); echo rc=$?
([ 5 -eq 5 ]); echo rc=$?
([ 5 -ne 5 ]); echo rc=$?
([ 2 -le 2 ]); echo rc=$?
([ 3 -ge 4 ]); echo rc=$?
([ -z "" ]); echo rc=$?
([ -n "" ]); echo rc=$?
([ "" ]); echo rc=$?
([ "x" ]); echo rc=$?
(v=x; [ -v v ]); echo rc=$?
([ -v nope ]); echo rc=$?
([ x = x -a y = y ]); echo rc=$?
([ x = y -o x = x ]); echo rc=$?
(set -e; [ -o errexit ]); echo rc=$?
(set -e; [ -o pipefail ]); echo rc=$?
([ -o bogus ]); echo rc=$?

#### builtins test form
printf 'content\n' > f.txt
(test -f f.txt); echo rc=$?
(test ! -f f.txt); echo rc=$?
(test); echo rc=$?
(test a = b); echo rc=$?
(test a = a); echo rc=$?
(test 1 -eq 1); echo rc=$?
(x=1; test -v x); echo rc=$?

#### builtins test errors are status 2 with a message
printf 'content\n' > f.txt
t() { local e; e=$("$@" 2>&1 >/dev/null); echo "rc=$? err=${e:+y}"; }
t [ 1 -eq x ]
t [ a b ]
t [ -f f.txt
t [
t [ x = y -a ]
t test 1 -eq x

#### builtins printf formats
(printf '%s|%d|%5.2f\n' text 42 3.14159); echo rc=$?
(printf '[%5.2f]\n' 12.3456); echo rc=$?
(printf '%s\n' one two three); echo rc=$?
(printf '%b\n' 'tab\there'); echo rc=$?
(printf '[%3d][%-3d][%04d]\n' 7 7 42); echo rc=$?
(printf '%s %s\n' '*' '$HOME'); echo rc=$?
(printf '%d\n' 007); echo rc=$?
(printf '%d-%d\n' 1 2 3 4); echo rc=$?
(printf -- '%s\n' -x); echo rc=$?
(printf "%s" -v x); echo rc=$?
(printf '\n'); echo rc=$?
(printf '%s\n'); echo rc=$?
(printf '%8s|%-8s|\n' right left); echo rc=$?

#### builtins printf -v assigns instead of printing
(printf -v msg '%s=%d' answer 42; printf '%s\n' "$msg"); echo rc=$?
(printf -v num '%5.2f' 3.5; printf '[%s]\n' "$num"); echo rc=$?
(printf -vx '%s' a; printf '[%s]\n' "$x"); echo rc=$?
(printf -v msg '%s=%d' answer 42); echo rc=$?

#### builtins printf number errors fail with status 1
t() { local e; e=$("$@" 2>&1 >/dev/null); echo "rc=$? err=${e:+y}"; }
(printf '%d' x); echo " rc=$?"
t printf '%d' x
t printf '%d' 5.9
(printf '%d' 5.9; printf '[%s]' "$?"); echo
(printf -v n '%d' y; echo "[$n]"); echo rc=$?
t printf -v n '%d' y

#### builtins let statuses
(let x=5; echo $x); echo rc=$?
(let x=0); echo rc=$?
(let x=5); echo rc=$?
(let "3>2"); echo rc=$?
(let "x=1, y=2"; echo $y); echo rc=$?
(let "x=2, y=0"); echo rc=$?
(let "x=4" "x++"; echo $x); echo rc=$?
(x=7; let "y=x*2"; echo $y); echo rc=$?
(let "z=-1"; echo $z); echo rc=$?
(let "x=2+3"; echo $x); echo rc=$?

#### builtins let errors report on stderr and fail
t() { local e; e=$("$@" 2>&1 >/dev/null); echo "rc=$? err=${e:+y}"; }
t let
t let "1/0"
t let "x=1 y=2"
t let "2+"

#### builtins declare scalars and attributes round trip
(declare X=1; declare -p X); echo rc=$?
(declare -x X=1; declare -p X); echo rc=$?
(declare -r R=1; declare -p R); echo rc=$?
(declare -i I=1+1; declare -p I); echo rc=$?
(declare -i I=5; I=I+1; declare -p I); echo rc=$?
(declare X="a b"; declare -p X); echo rc=$?
(declare -i X=0x10; declare -p X); echo rc=$?
(typeset X=1; declare -p X); echo rc=$?
(declare X; declare -p X); echo rc=$?
(declare -i NEW; declare -p NEW); echo rc=$?

#### builtins declare arrays
(declare -a arr=(a b); declare -p arr); echo rc=$?
(declare arr=(a b); declare -p arr); echo rc=$?
(typeset -a arr=(a b); declare -p arr); echo rc=$?
(declare -a arr=(a b); declare -a arr=([0]="a" [1]="b"); declare -p arr); echo rc=$?
(declare -a arr=(a b); declare -a arr+=([2]=c); declare -p arr); echo rc=$?
(X=s; declare -a X; declare -p X); echo rc=$?
(declare -a arr; arr[1]=x; declare -p arr); echo rc=$?
(declare -A m=([k]=v); declare -p m); echo rc=$?
(declare -A m=([k]=v); unset 'm[k]'; declare -p m); echo rc=$?

#### builtins declare listing and errors
(declare -p NOPE 2>/dev/null; echo st=$?); echo rc=$?
(declare -f; echo st=$?); echo rc=$?
(declare -F; echo st=$?); echo rc=$?
(declare -f nosuch 2>/dev/null; echo st=$?); echo rc=$?

#### builtins unset removes variables and elements
(declare -a arr=(a b c); unset 'arr[1]'; declare -p arr); echo rc=$?
(declare -a arr=(a b c); unset 'arr[-1]'; declare -p arr); echo rc=$?
(declare -a arr=(a b); unset 'arr[0]' 'arr[1]'; declare -p arr); echo rc=$?
(declare X=1; unset X; declare -p X 2>/dev/null; echo st=$?); echo rc=$?
(unset NOPE; echo st=$?); echo rc=$?
(declare -r R=1; unset R; echo st=$?); echo rc=$?

#### builtins readonly and export
(readonly R=1; readonly R=2; echo st=$?); echo rc=$?
(readonly -a arr=(a b); declare -p arr); echo rc=$?
(readonly RX=1; readonly -p RX; echo st=$?); echo rc=$?
(export X=1; export -n X; declare -p X); echo rc=$?
(X=1; export X; /bin/sh -c 'echo x=$X'); echo rc=$?
(export Y=2; /bin/sh -c 'echo y=$Y'); echo rc=$?
(export -p X; echo st=$?); echo rc=$?
(export arr=(1 2); declare -p arr); echo rc=$?
(export NOT_SET_KOA; echo st=$?); echo rc=$?

#### builtins assigning to a readonly variable aborts the script
readonly R=1
R=2
echo st=$?

#### builtins local outside a function fails
(local X=1; echo "st=$?"); echo rc=$?
(local -a arr=(a b); echo "st=$?"); echo rc=$?

#### builtins read splits a here-string on IFS
(read a b <<< 'x y z'; echo "[$a][$b]")
(read a <<< 'x y z'; echo "[$a]")
(read a b c <<< 'x y'; echo "[$a][$b][$c]")
(read a b <<< 'x  y   z'; echo "[$a][$b]")
(read a b <<< 'x y  '; echo "[$a][$b]")
(read x <<< ''; echo "[$x] $?")
(read -a arr <<< 'a b  c'; echo "${#arr[@]}:${arr[1]}")
(IFS=':'; read a b <<< 'a:b:c'; echo "[$a][$b]")
(IFS=':'; read -a arr <<< 'a:b:c'; echo "${#arr[@]}:${arr[2]}")
(IFS=; read a b <<< 'x y'; echo "[$a][$b]")

#### builtins read backslash handling depends on -r
printf 'ab\\\ncd\n' > cont
(read -r a b <<< 'x\ y'; echo "[$a][$b]")
(read a b <<< 'x\ y'; echo "[$a][$b]")
(read -r x <<< '\n'; echo "[$x]")
(read x < cont; echo "[$x] $?")

#### builtins read -n and -d limit the record
printf 'abc\n' > three
(read -n 2 x <<< 'abcdef'; echo "[$x]")
(read -n 99 x <<< 'ab'; echo "[$x] $?")
(read -d ':' x <<< 'a:b:c'; echo "[$x]")
(read -d ':' a b <<< 'a:b:c'; echo "[$a][$b]")
(read -n 2 x < three; echo "[$x] $?")
(read -n 0 x <<< 'ab'; echo "[$x] $?")
(read -n zz x; echo "$?") < /dev/null
(read -n -1 x; echo "$?") < /dev/null

#### builtins read from a file and reports EOF status
printf 'hello world\nsecond\n' > two
(read -r line < two; echo "[$line] $?")
(read -r l1 < two; read -r l2 < two; echo "$l1|$l2")
(read x < /dev/null; echo "[$x] $?")

#### builtins read consumes one record from the process stdin
printf 'abc' | { read x; echo "[$x] $?"; }
printf 'a\nb\n' | { read a; read b; echo "$a$b"; }
printf 'a\nb\nc\n' | { read a; read b; read c; echo "$a$b$c"; }
(printf 'a\\nb' | read -r x; echo $?)
(printf 'a\nb\n' | read -r x; echo $?)

#### builtins read prompt and silent are no-ops off a terminal and names are validated
(read -p 'PR> ' x <<< 'v'; echo "[$x]")
(read -s x <<< 'v'; echo "[$x] $?")
(read x 9; echo "$?") < /dev/null
(read -a 9; echo "$?") < /dev/null
(read REPLY <<< '  x  '; echo "[$REPLY]")
(read <<< '  x  '; echo "[$REPLY]")

#### builtins mapfile reads records into an array
printf 'p\nq' > no-nl; printf 'aXbX' > keep
(mapfile -t arr <<< $'a\nb\nc'; echo "${#arr[@]} ${arr[0]} ${arr[2]}")
(readarray -t arr <<< 'q'; echo "${arr[0]}")
(mapfile -t -n 2 arr <<< $'a\nb\nc'; echo "${#arr[@]}")
(mapfile -t -s 1 arr <<< $'a\nb\nc'; echo "${arr[0]}")
(mapfile -t -d ':' arr <<< 'a:b'; echo "${#arr[@]}:${arr[1]}")
(mapfile arr <<< 'x'; echo "${MAPFILE[0]}")
(mapfile -t arr <<< ''; echo "${#arr[@]}")
(mapfile -t -s 5 arr <<< $'a\nb'; echo "${#arr[@]} $?")
(mapfile -t arr < /dev/null; echo "${#arr[@]} $?")
(mapfile -t arr < no-nl; echo "${#arr[@]}:${arr[1]}")
(mapfile -t -d X arr < keep; echo "${#arr[@]}:${arr[1]}")
(mapfile arr < keep; echo "[${arr[0]}]")
(mapfile 9; echo "$?") < /dev/null

#### builtins shift moves the positional parameters
(set -- a b c; shift 2; echo "$# $1")
(set -- a b c; shift; echo "$# $1")
(set -- a b c; shift; shift; echo "$# $1")
(set -- a; shift; echo "$#")
(shift; echo "$?")
(set -- a b; shift 0; echo "$# $?")
(set -- a b; shift 5; echo "$?")
(set -- a b c; shift -- 1; echo "$1 $?")
(set -- a b; shift +1; echo "$# $?")
(set -- a b; shift 1 2); echo rc=$?
(set -- a b; shift abc); echo rc=$?
(set -- a b; shift -1; echo "$?")

#### builtins getopts walks option characters across words
(set -- -ab -c val; OPTIND=1; getopts 'abc:' o; echo "$o $OPTIND"; getopts 'abc:' o; echo "$o $OPTARG $OPTIND"; getopts 'abc:' o; echo "$o $OPTARG $OPTIND")
(set -- -a -b; OPTIND=1; getopts 'ab' o; echo "$o $OPTIND"; getopts 'ab' o; echo "$o $OPTIND $?")
(set -- x; OPTIND=1; getopts 'a' o; echo "$o $?")
(getopts 'a' o; echo "$o $OPTIND $?")
(set -- -z; OPTIND=1; getopts 'ab' o; echo "$o $?")
(set -- -z; OPTIND=1; getopts ':ab' o; echo "$o $OPTARG $?")
(set -- -c; OPTIND=1; getopts 'c:' o; echo "$o $?")
(set -- -c; OPTIND=1; getopts ':c:' o; echo "$o $OPTARG $?")
(set -- -cval; OPTIND=1; getopts 'c:' o; echo "$o $OPTARG $OPTIND")
(set -- a; OPTIND=1; getopts 'a' o -- -a; echo "$o $OPTIND $?")
(set -- - -a; OPTIND=1; getopts 'a' o; echo "$o $OPTIND $?")
(OPTIND=1; getopts 'abc' o -a; echo "$o $OPTIND")
(unset OPTIND; getopts 'a' o -a; echo "$o $OPTIND")
(OPTIND=0; set -- -a; getopts 'a' o; echo "$o $OPTIND $?")
(OPTIND=99; getopts 'a' o -a; echo "$o $OPTIND $?")
(getopts 'a' 9; echo "$?")
(getopts; echo "$?")

#### builtins shell variables reach children only when exported
(X=1; export Y=2; Z=3; export Z; /bin/sh -c 'echo x=${X-unset} y=${Y-unset} z=${Z-unset}')
(T=once /bin/sh -c 'echo in=${T-unset}'; /bin/sh -c 'echo after=${T-unset}'; echo shell=$T)

#### builtins redirections apply left to right
both() { /bin/sh -c 'echo out; echo err >&2'; }
both 2>&1 >first; cat first
both >second 2>&1; sort second

#### builtins diagnostics follow stderr redirections
cat missing-file 2>errors; echo status=$?
[ -s errors ] && echo logged

#### builtins field splitting and quoting
f() { /usr/bin/printf '[%s]' "$@"; echo; }
v='  a  b   c '; set -- $v; f "$@"
v='a  b'; set -- "$v"; f "$@"
(IFS=:; v=a:b::c:; set -- $v; f "$@")
(IFS=': '; v='a : b'; set -- $v; f "$@")
(IFS=; v='a b'; set -- $v; f "$@")
(set -- 'a b' '' c; set -- "$@"; f "$@")
(set -- 'a b' c; set -- $@; f "$@")
(set --; set -- "$@" x; f "$@")
(e=; set -- $e x "$e" ''; f "$@")
(set -- a b c; IFS=-; echo "$*"; IFS=; echo "$*")

#### builtins PIPESTATUS scalar and exit status
/bin/sh -c 'exit 3' | /bin/sh -c 'exit 2' | /bin/true; echo $PIPESTATUS
(exit 7); echo $?

#### builtins grep -q match and no-match statuses
printf 'alpha\nbeta\n' > g
(grep -q alpha g); echo rc=$?
(grep -q zzz g); echo rc=$?
(grep --quiet alpha g); echo rc=$?
(grep --silent zzz g); echo rc=$?
(grep -q alpha g missing); echo rc=$?
printf 'a\nb\n' | grep -q a; echo rc=$?
printf 'a\n' | grep -q z; echo rc=$?

#### builtins grep patterns that could match a newline stay inside one line
printf 'ab\ncd\nxx\n' > nl
grep '[^z]c' nl | wc -l
grep 'b[[:space:]]c' nl | wc -l
grep -E 'b\Wc' nl | wc -l
grep -E 'b.c' nl | wc -l
grep -E '^c' nl
grep -E 'b$' nl
grep -E '[^z]d$' nl
grep -E 'x[^z]*$' nl

#### builtins grep -q missing files report status 2
printf 'alpha\n' > g
(grep -q zzz missing); echo rc=$?
(grep -qs zzz missing); echo rc=$?
(grep -q alpha missing); echo rc=$?
(grep -q zzz g missing); echo rc=$?
(grep -s zzz missing); echo rc=$?
