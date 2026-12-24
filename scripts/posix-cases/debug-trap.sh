#### DEBUG runs before each simple command with BASH_COMMAND set
trap 'echo "[$LINENO $BASH_COMMAND]"' DEBUG
echo   a    "b"
x=1   y=2
false; echo $?
! true
echo c >/dev/null 2>&1 <<<x
a=(1 "2 3") b+=x c[1]=2

#### DEBUG runs before for, case, select, (( and [[
trap 'echo "[$BASH_COMMAND]"' DEBUG
for i in 1 2; do
  echo $i
done
set -- p; for i; do :; done
case $i in p) echo one;; esac
[[ $i == p ]] && echo t
(( i = 3 )) || :
while (( i < 5 )); do i=$((i+1)); done
for ((i=0; i < 2; i++)); do :; done
for ((;;)); do break; done
select q in a b; do echo $q; done <<<1 2>/dev/null
if true; then echo y; fi

#### DEBUG runs for each stage of a pipeline and for a background command
trap 'echo "[$BASH_COMMAND]" >&2' DEBUG
{ echo a | cat | cat; } 2>&1
{ sleep 0 & wait; } 2>&1

#### DEBUG stays out of functions, subshells and sourced files
echo 'echo sourced' > s.sh
trap 'echo "D $BASH_COMMAND"' DEBUG
f() { echo in; trap -p DEBUG; }
f; (echo sub); z=$(echo cs); echo "$z"; . ./s.sh; eval 'echo ev'

#### set -T takes DEBUG and RETURN into functions and subshells
echo 'echo sourced' > s.sh
f() { echo in; }
trap 'echo "D $BASH_COMMAND"' DEBUG; set -T
f; (echo sub); z=$(echo cs); echo "$z"; . ./s.sh
trap - DEBUG; trap 'echo ret' RETURN; f; set +T; f

#### a DEBUG trap set in a function stays, one removed there comes back
g() { trap 'echo G' DEBUG; echo ing; }; g; echo after; trap - DEBUG
trap 'echo old' DEBUG; r() { trap - DEBUG; echo r; }; r; echo x; g; echo y

#### a DEBUG trap does not trigger itself
n=0; h() { n=$((n+1)); echo "h $n"; }
trap 'h; echo t' DEBUG
echo a; echo b

#### a DEBUG trap can remove itself
trap 'echo once; trap - DEBUG' DEBUG
echo one; echo two

#### DEBUG keeps the status and PIPESTATUS
trap 'false' DEBUG
(exit 3); echo $?; false | true | (exit 4); echo "${PIPESTATUS[@]}"

#### exit in a DEBUG trap ends the shell
trap 'exit 7' DEBUG
echo no

#### exit in a DEBUG trap ends a subshell and a loop
(trap '[[ $i == 2 ]] && exit 5' DEBUG; for i in 1 2 3; do echo $i; done; echo no); echo $?

#### a counter in DEBUG
trap '((n++))' DEBUG
:; :; for i in 1 2; do :; done; trap - DEBUG; echo $n

#### DEBUG set and removed inside a loop
for i in 1 2 3; do
  [[ $i == 2 ]] && trap 'echo "D $i"' DEBUG
  [[ $i == 3 ]] && trap - DEBUG
  echo $i
done

#### an empty DEBUG trap runs nothing
trap '' DEBUG; echo a; trap -p DEBUG; trap - DEBUG; trap -p DEBUG

#### ERR sees BASH_COMMAND and the line of the failure
trap 'echo "E $LINENO $BASH_COMMAND"' ERR

false
ls /nonexistent 2>/dev/null
true | false
(( 0 ))

#### LINENO counts on from the command in a trap of several lines
trap 'echo $LINENO
echo $LINENO' DEBUG

echo a

#### functrace is an option
set -o functrace; echo $-; shopt -po functrace; set +T; shopt -qo functrace; echo $?
