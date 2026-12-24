#### disown drops the current, a named and every job
sleep 1 & disown; echo $?; jobs; disown 2>/dev/null; echo $?
sleep 1 & sleep 1 & disown -a; echo $?; jobs; disown -a; echo $?; disown -r; echo $?

#### disown takes job numbers, pids and texts
sleep 1 & p=$!; disown $p; echo $?; jobs
n() { jobs > out; wc -l < out; }
sleep 1 & sleep 1.5 & disown '%?1.5'; echo $?; n; disown %+; echo $?; n
sleep 1 & disown -h %%; echo $?; n; disown -r; n

#### disown reports a missing job and a bad option
disown %9 2>/dev/null; echo $?; disown abc 2>/dev/null; echo $?; disown 99999 2>/dev/null; echo $?; disown -x 2>/dev/null; echo $?
disown %9 2>&1 | sed 's/.*disown/disown/'

#### wait ignores a disowned job unless it is named
sleep .2 & p=$!; disown; wait %1 2>/dev/null; echo $?; wait $p; echo $?

#### caller in functions
c() { caller "$@" > out; local s=$?; sed 's,/.*/,,' out; echo $s; }
f() { c; c 0; c 1; c 5; }
g() {
  f
}
g; caller; echo $?; caller 0; echo $?; caller x 2>/dev/null; echo $?

#### caller outside functions without a script file
## stdin
f() { caller; caller 0; echo $?; }; f; caller; echo $?; (caller); echo $?; eval caller; echo $?

#### caller walks through a script file
cat > s.sh <<'S'
trace() { local i=0; while caller $i > out; do sed 's,/.*/,,' out; ((i++)); done; }
a() { trace; }
b() {
  a
}
b
S
. ./s.sh
echo 'caller | sed s,/.*/,,; caller 0 | sed s,/.*/,,; k() { b; }; k' > t.sh; . ./t.sh

#### caller in substitutions
f() { x=$(caller 0); echo "$?"; read -r l fn _ < <(caller 0; echo end); echo "[$fn]"; }
f

#### LINENO after a call is the line of the caller
f() {
  :
}
echo "$LINENO $(f) $LINENO"; f; echo "$LINENO"

#### local works in a pipeline inside a function
f() { echo a | { local x; read x; echo "$x ${FUNCNAME[0]}"; }; echo b | while read y; do local z=$y; echo "$z"; done; }; f
f() { { local v=1; echo $v; } & wait; }; f

#### compgen lists functions, variables and aliases
foo() { :; }; fob() { :; }; zedx=1; zeby=2; alias zal=ls
compgen -A function fo; compgen -v ze; compgen -A variable ze; compgen -a z; compgen -A function nope; echo $?

#### compgen lists files and directories
mkdir -p dir1/sub d2; : > file1; : > .hid; : > 'a b'; : > dir1/x
compgen -f | sort; compgen -f d | sort; compgen -f dir1/ | sort; compgen -d | sort; compgen -d dir1/; compgen -f ./f; compgen -f nope; echo $?

#### compgen lists builtins, reserved words and commands
compgen -b ech; compgen -k; compgen -k wh; compgen -A builtin compg; compgen -A keyword sel
mkdir bin; printf '#!/bin/sh\n' > bin/zqprog; chmod 755 bin/zqprog; : > bin/zqplain; zqfun() { :; }
PATH=$PWD/bin; compgen -c zq; compgen -A command zq; compgen -c while

#### compgen -G lists the matches of a pattern
: > a1; : > b1; : > c2; compgen -G '*1'; echo $?; compgen -G 'nope*'; echo $?; compgen -G 'a1'; compgen -G 'zz'; echo $?
if compgen -G '*2' > /dev/null; then echo yes; fi

#### compgen -W expands and splits the words
v='x1 x2'; compgen -W 'one two onto' on; compgen -W 'one two onto' -- on; compgen -W 'a $v $(echo cs) "q r" {m,n}'
compgen -W "a 'b c' d\\ e"; compgen -W '*'; compgen -W ''; echo $?; compgen -W 'a' b; echo $?; compgen -W '-a --all' -- --a
IFS=:; compgen -W 'a b:c d'; IFS=$' \n'; compgen -W $'l1\nl2 l;3 (x) #y'

#### compgen adds and filters text
compgen -P pre- -S -suf -W 'a b'; compgen -X 'a*' -W 'ab cd'; compgen -X '!a*' -W 'ab cd'

#### compgen fills an array as completion functions do
opts='--help --host --version'; cur=--h; COMPREPLY=($(compgen -W "$opts" -- "$cur")); echo "${#COMPREPLY[@]} ${COMPREPLY[*]}"

#### compgen refuses what it does not know
compgen -A bogus 2>/dev/null; echo $?; compgen -Z 2>/dev/null; echo $?; compgen; echo $?

#### a sourced completion file loads
cat > comp.sh <<'S'
_foo() { local cur=${COMP_WORDS[COMP_CWORD]}; compopt -o nospace; COMPREPLY=($(compgen -W 'a b' -- "$cur")); }
complete -F _foo foo
complete -o nospace -o default -W 'x y' bar baz
complete -D -F _foo
S
. ./comp.sh; echo $?; complete -p nope 2>/dev/null; echo $?; compopt -o nospace 2>/dev/null; echo $?; complete -W x 2>/dev/null; echo $?
