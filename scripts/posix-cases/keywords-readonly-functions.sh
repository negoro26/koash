#### type names the reserved words
for w in if then else elif fi for while until do done case esac function select time in '{' '}' '!' '[[' ']]' coproc; do echo "$w $(type -t "$w")"; done
type if; type -p if; echo $?; type -P if; echo $?
command -v if; command -V while
type -a if

#### readonly -f keeps a function
f() { echo first; }; readonly -f f; echo $?
f() { echo second; } 2>/dev/null; echo $?
f; unset -f f 2>/dev/null; echo $?; unset f 2>/dev/null; echo $?; f
readonly -f nosuch 2>/dev/null; echo $?
g() { :; }; declare -fr g; export -f g
declare -F; readonly -f | grep '^declare'
{ f() { :; }; echo "stage $?"; } 2>/dev/null | cat
{ unset -f f; echo "job $?"; } 2>/dev/null & wait
/proc/$$/exe -c 'g() { echo new; }; g'

#### export takes the array flags
export -a list=(1 2); echo "$? ${list[1]}"; declare -p list
export -A map=([k]=v); declare -p map
export -a one=5; declare -p one

#### source reads a here-string, a here-document and a pipe
. /dev/stdin <<< 'echo sourced; v=1'; echo "$v"
source /dev/stdin arg <<< 'echo "again $1"'
. /dev/stdin <<X
echo document
X
. /dev/fd/0 <<< 'echo descriptor'
echo 'echo piped; w=3' | { . /dev/stdin; echo "$w"; }
. /dev/fd/3 3<<< 'echo three'

#### kill finds a job that ended until wait or jobs reports it
sleep 0 & sleep 0.2; kill %1; echo $?; kill -0 %+; echo $?; kill %sleep; echo $?
(kill %1 2>/dev/null; echo $?)
wait; kill %1 2>/dev/null; echo $?
kill %7 2>/dev/null; echo $?
