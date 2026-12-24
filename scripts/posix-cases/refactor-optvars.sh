#### option test sees noclobber
set -o noclobber
[ -o noclobber ]; echo $?
[[ -o noclobber ]]; echo $?
set +o noclobber
[ -o noclobber ]; echo $?
[[ -o noclobber ]]; echo $?

#### option test follows every set option
set -o errexit -o noglob -o nounset -o pipefail
for o in errexit noglob nounset pipefail noclobber hashall nosuchoption; do
  [ -o $o ]; a=$?
  [[ -o $o ]]; echo "$o $a $?"
done

#### shopt reads back what it set
shopt -s failglob; shopt failglob; echo $?
shopt -q failglob; echo $?
shopt -u failglob; shopt failglob; echo $?
shopt -q failglob; echo $?

#### shopt listing follows implemented options
shopt -s failglob nocasematch
shopt -s | while read n s; do case $n in failglob|nocasematch) echo "$n $s";; esac; done
shopt -u failglob
shopt -s | while read n s; do case $n in failglob|nocasematch) echo "$n $s";; esac; done

#### set -o lists every option
set -o

#### set -o lists changed options
set -o noclobber -o pipefail
set -o | while read n s; do case $n in noclobber|pipefail|errexit) echo "$n $s";; esac; done

#### bare variable listing quotes like bash
e=; t='a~b'; h='#a'; tl='~a'; w='a b'; q="it's"; c=$'a\001b\r\n'; ex='a!b'; br='{a}'; eq='a=~'
for v in e t h tl w q c ex br eq; do
  declare | while IFS= read -r l; do case $l in "$v="*) printf 'declare %s\n' "$l";; esac; done
  set | while IFS= read -r l; do case $l in "$v="*) printf 'set %s\n' "$l";; esac; done
done

#### declared but unset variables are not listed bare
declare xx
declare | while IFS= read -r l; do case $l in xx*) echo "declare $l";; esac; done
set | while IFS= read -r l; do case $l in xx*) echo "set $l";; esac; done
declare -p xx

#### compound arrays list like bash
a=(x $'p\tq' 'y"z$')
declare -A m=([j]=$'c\001')
declare -p a m
declare | while IFS= read -r l; do case $l in a=*|m=*) echo "$l";; esac; done
set | while IFS= read -r l; do case $l in a=*|m=*) echo "$l";; esac; done

#### quoted parameter transform escapes controls in octal
e=; c=$'a\001b\r\n\t\\'; q="it's"
echo "${e@Q}" "${c@Q}" "${q@Q}"

#### trap listing quotes commands
trap 'echo "it'\''s"' EXIT
trap

#### alias and command quote single quotes
alias zz='it'\''s'
alias zz
command -v zz
command -V zz

#### declare family request precedence
readonly r1=1
readonly -p | while IFS= read -r l; do case $l in *r1=*) echo "$l";; esac; done
export x1=1
export -n x1
export -p | while IFS= read -r l; do case $l in *' x1'*) echo "$l";; esac; done
declare -p r1
f() { local -r l1=1; declare l2=2; declare -g g1=3; declare -p l1 l2; }
f
declare -p g1
