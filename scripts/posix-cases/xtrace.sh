#### set -x quotes the words of a command
exec 2>&1; set -x
echo a "b c" '' $'x\ty' 'it'\''s' 'a"b' '$x' '*' '~' a=b '#c' 'x#' '{a,b}' $'\x01' '!' '^' , ':~' 'a=~' '[' ']' - % @ '\' $'\e[0m' $'l1\nl2'
[ "a b" = c ]; test -n ""

#### set -x and assignments
exec 2>&1; set -x
a=1; b="x y"; a=2 b=3; c=; a+=5; n=$((1+2)) s=$(echo hi); HOME=/h; t=~/x; s+=" y"
arr=(1 "2 3" $a); arr[1]="z z"; arr[1+1]=q; arr+=(4); arr=([2]=a [5]="b c"); arr=(); arr=( 1
2 )
declare -A m; m[k 2]=5; m["$a"]=2; m=([x]=1 ["y z"]="$a")

#### set -x and assignments before a command
exec 2>&1; set -x
A=1 B="x y" env true; A=5 true; A=1 $(echo echo) z; A=1 $nothing

#### set -x and declaration builtins
exec 2>&1; set -x
declare x="1 2" y; export E="q r" F=1 G; readonly R="r 1"; typeset t="a b"; declare -i n=1+1; n+=3
f() { local v="$x" w=1; readonly q="1 2"; }; f

#### set -x and [[ ]]
exec 2>&1; set -x; a=b1; re='a b'
[[ -n $a ]]; [[ $a == b* ]]; [[ $a = "x y" && 1 -lt 2 || -f /x ]]; [[ x ]]; [[ '' ]]; [[ $a == "b*" ]]; [[ -z "" ]]
[[ $a != 'a b'* ]]; [[ a < b ]]; [[ ! -z x ]]; [[ ! x ]]; [[ x =~ ^(x|"a b")$ ]]; [[ 'a b' =~ $re ]]; [[ 'a b' == $re ]]
[[ a == '' ]]; [[ '' == a ]]; [[ -v re ]]; [[ 1+1 -eq 2 ]]; [[ x == [a-z]"[" ]]; [[ (a == a) || b == b ]]; [[ x =~ "a.c" ]]

#### set -x and (( ))
exec 2>&1; i=1; a=(5 6); set -x
((i+1)); (( a[$i] > 1 )); (( $i + ${#a[@]} )); (( $(echo 2) + `echo 3` )); (( i = i
+ 1 )); (($i)); ((a[i]=$i)); (( i++ )); echo $i; let "x = $i" i+=1

#### set -x and loops
exec 2>&1; i=2; a="x y"; set -x
for v in 1 "2 3" $a; do echo $v; done; for v in; do :; done
for ((i=0;i<2;i++)); do :; done; for ((j=$i; j<"4"; j++)); do :; done; for ((;;)); do break; done; for (( i = 0 ; i < 1 ; i++ )) ; do :; done
while read -r l; do echo "$l"; done <<< "a b"; until true; do :; done
set -- p "q r"; for v; do :; done; for v in $a "$a" {1..2} $(echo 1); do :; done

#### set -x and select
exec 2>&1; set -x; select s in a "b c"; do break; done <<< 1

#### set -x and case, if and functions
exec 2>&1; b="x y"; set -x
case "$b" in x) ;; *) echo m ;; esac; case a"b c" in *) ;; esac; case $b in "x y") ;; esac
if true; then echo t; else echo e; fi; ! true; true && false || :
f() { echo in "$1"; return 3; }; f "a b"; echo $?; unset -f f

#### set -x repeats the first character of PS4 for each level
exec 2>&1; set -x
x=$(echo hi; echo "$(echo deep)"); echo $(echo w); eval 'echo ev "1 2"'; eval 'eval "echo two"'; ( echo sub; (echo sub2) ); { echo g; }
echo 'echo src $1' > s; . ./s arg; PS4='ab '; echo $(echo $(echo q))

#### set -x in traps
exec 2>&1; set -x
trap 'echo err' ERR; false; f() { trap 'echo ret' RETURN; }; f; trap 'echo ex' EXIT

#### PS4 is expanded for every line
exec 2>&1; PS4='+${BASH_SOURCE##*/}:${LINENO}:${FUNCNAME[0]}: '
echo 'echo src
echo two' > s
f() {
  echo in; g
}
g() { return 3; }
set -x
f
for i in 1; do
  echo b
  (( i ))
done
case x in
  x) [[ a ]] ;;
esac
. ./s; eval 'echo e1
echo e2'

#### PS4 with escapes, substitutions, an empty value and none
exec 2>&1; PS4='$(echo P)> '; set -x; echo a; false; echo $?; (exit 4); echo "${PIPESTATUS[@]}"
PS4='$(exit 3)+ '; true; echo $?; PS4='`echo bt` '; echo u; PS4='"q"+ '; echo v; PS4=; echo n; unset PS4; echo o

#### PS4 starts as a plus and a space
echo "[$PS4]"; exec 2>&1; PS4='# '; set -x; echo a

#### set +x is traced and then nothing is
exec 2>&1; set -x; echo a; set +x; echo b; set -o xtrace; echo c; { set +x; } 2>/dev/null; echo d; echo $-

#### the trace follows the redirection around a command, not its own
set -x; { echo a; } 2> out; echo b 2>/dev/null; f() { echo in; }; f 2>> out; exec 2>> out; echo c; set +x; cat out

#### a trace in a pipeline stage and in the background
exec 2>&1; set -x; f() { echo "$1"; }
echo a | /bin/cat > /dev/null 2>&1; { set +x; } 2>/dev/null
{ set -x; { echo x; } 2>&1 | /bin/cat; f "a b" 2>&1 | { set +x; /bin/cat; }; } 2>/dev/null
set -x; { echo bg "1 2"; } & { set +x; } 2>/dev/null; wait

#### BASH_XTRACEFD sends the trace to a file descriptor
exec 7> tr; BASH_XTRACEFD=7; set -x; echo one; echo two 2>&1; (echo three); f() { echo four; }; f 2>/dev/null; x=$(echo five); /bin/echo six; echo seven | /bin/cat
set +x; echo; sort tr

#### an empty BASH_XTRACEFD sends the trace to stderr
exec 2>&1 7> tr; set -x; BASH_XTRACEFD=7; echo a; BASH_XTRACEFD=; echo b; BASH_XTRACEFD=2; echo c; set +x; cat tr

#### set -x shows a command once
exec 2>&1; set -x; command echo q; builtin echo w; exec 5>&1; > f; echo a > f; : ${zz:=1}; type cd; shift 0; $nothing

#### set -x leaves the status and the loop result alone
exec 2> /dev/null; PS4='$(false)+ '; s=0; set -x; for ((i=0;i<50;i++)); do s=$((s+i)); done; echo $s $i; false; echo $?; [[ a == b ]]; echo $?; (( 0 )); echo $?; case x in y) ;; esac; echo $?

#### BASH_SOURCE lists the file of every call
echo 'echo "${BASH_SOURCE[@]##*/}|${#BASH_SOURCE[@]}"; g() { echo "${BASH_SOURCE[0]}|${FUNCNAME[@]}"; }; g' > s
. ./s; g; f() { . ./s; echo "${#BASH_SOURCE[@]}"; }; f; echo "${#BASH_SOURCE[@]}"; [[ ${BASH_SOURCE[0]} == "$0" ]]; echo $?
