#### ERR without errtrace stays out of functions
trap 'echo "E $LINENO [$BASH_COMMAND]"' ERR
f() { false; echo in; }; f; (false); x=$(false; echo sub); echo "$x"
f() { return 3; }; f

#### set -E takes ERR into functions, subshells and substitutions
set -E; trap 'echo "E $LINENO [$BASH_COMMAND]"' ERR
f() {
  false
  echo in
}
f
(false)
(false; echo s)
x=$(false; echo sub); echo "$x"
g() { return 3; }; g
y=$(exit 2)
f || echo no
if f; then echo cond; fi
{ false; echo p; } | cat
false | cat
cat <(false; echo ps)

#### set -E with errexit ends in the function
set -Eeuo pipefail; trap 'echo "E $? $LINENO [$BASH_COMMAND]"' ERR
f() {
  echo a
  ls /nonexistent 2>/dev/null
  echo b
}
f
echo no

#### errexit ends a subshell with ERR in both shells
set -Ee; trap 'echo "E $? [$BASH_COMMAND]"' ERR
(echo a; false; echo b); echo no

#### errexit in a substitution
set -Ee; trap 'echo "E $? [$BASH_COMMAND]" >&2' ERR
shopt -s inherit_errexit
x=$(false; echo b) 2>/dev/null
echo no

#### a trap set in a function without errtrace
f() { trap 'echo E' ERR; false; }; f; false; echo end

#### a trap removed in a function
trap 'echo E' ERR; f() { trap - ERR; }; f; false; echo end; set -E; f; false; echo end

#### EXIT sees the command that ended the shell
trap 'echo "X $? [$BASH_COMMAND]"' EXIT; set -e
echo a
ls /nonexistent 2>/dev/null

#### EXIT sees exit
trap 'echo "X $? [$BASH_COMMAND]"' EXIT
f() { exit 3; }; f

#### EXIT at the end
trap 'echo "X $? [$BASH_COMMAND]"' EXIT
echo last

#### EXIT under errexit from a function
trap 'echo "X $? [$BASH_COMMAND]"' EXIT; set -e
f() { echo a; false; }; f

#### BASH_COMMAND through a handler function
on_err() { echo "err $1: $BASH_COMMAND"; }
set -E; trap 'on_err $LINENO' ERR
f() { grep -q zz /dev/null; }; f; for i in 1; do false; done

#### set -T RETURN in functions and subshells
set -T; trap 'echo "R ${FUNCNAME[0]}"' RETURN
f() { echo f; }; g() { f; echo g; }; g; (f); x=$(f); echo "$x"
set +T; f

#### errtrace option
set -E; echo $-; shopt -qo errtrace; echo $?; set +o errtrace; shopt -qo errtrace; echo $?; set -o errtrace; case $- in *E*) echo yes;; esac

#### printf %Q
printf '%Q\n' 'a b' '' x "it's" $'t\tb'; printf '%.3Q|%8Q|%-8Q|\n' 'a b c' 'a b' 'a b'; printf '%.2q|%.0Q|%.1Q\n' 'a b' 'a b' '$x'; printf '%8.2Q|%q\n' 'a b' 'a b'; printf '%Q'; printf '%.*Q|\n' 2 'x y'

#### functions in pipelines and background commands with set -E and set -T
set -ET; trap 'echo "E [$BASH_COMMAND]"' ERR; f() { false; echo in; return 2; }
f | cat; f & wait $!; echo $?
trap - ERR; trap 'echo "D [$BASH_COMMAND]"' DEBUG; g() { :; }; g >o & wait; cat o; true | cat

#### ERR in a sourced file and in eval
printf 'false\necho s\n' > s.sh; trap 'echo "E $LINENO [$BASH_COMMAND]"' ERR
. ./s.sh; eval false; echo end

#### LINENO inside parts of a pipeline
echo a

{ echo $LINENO
  echo $LINENO; } | cat
cat <(echo $LINENO)
