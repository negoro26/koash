#### the handler gets the command and its arguments, and gives the status
command_not_found_handle() { echo "[$#] $*"; return 42; }
nosuch a 'b c'; echo "$?"
command nosuch d; echo "$?"
if nosuch; then echo yes; else echo no; fi
! nosuch; echo "$?"
PATH=/nowhere nosuch; echo "$?"

#### the handler cannot change the shell
command_not_found_handle() { x=changed; cd /; echo "$V $BASH_SUBSHELL"; exit 7; echo never; }
x=kept here=$PWD
V=set nosuch; echo "$? $x"
[ "$PWD" = "$here" ] && echo same folder
[ "$BASHPID" = $$ ] && echo same shell

#### the handler in pipelines, background jobs and substitutions
command_not_found_handle() { echo "got $1"; cat; return 5; }
echo input | nosuch; echo "last ${PIPESTATUS[*]}"
nosuch < /dev/null | cat; echo "first ${PIPESTATUS[*]}"
nosuch a < /dev/null & wait $!; echo "job $?"
x=$(nosuch < /dev/null); echo "$x $?"
nosuch <<< here > out; cat out

#### the handler runs only for a name that is on no PATH folder
command_not_found_handle() { echo handler; return 9; }
./nosuch 2>/dev/null; echo "path $?"
/no/such 2>/dev/null; echo "absolute $?"
(exec nosuch) 2>/dev/null; echo "exec $?"
exec nosuch 2>/dev/null | cat; echo "exec stage ${PIPESTATUS[*]}"
builtin nosuch 2>/dev/null; echo "builtin $?"
env nosuch 2>/dev/null; echo "env $?"
mkdir bin bin/folder; touch bin/plain; PATH=$PATH:$PWD/bin
plain 2>/dev/null; echo "not executable $?"
folder; echo "folder $?"
source nosuch 2>/dev/null; echo "source $?"
"" ; echo "empty $?"

#### a handler that calls an unknown command
D=0
command_not_found_handle() { echo "$1 $D"; D=$((D + 1)); [ $D -gt 3 ] && return 9; nosuch$D; echo "after $? $D"; return $D; }
nosuch; echo "$? $D"

#### the handler and the options of the shell
command_not_found_handle() { echo start; false; echo "end $?"; }
(set -e; nosuch; echo never); echo "$?"
(set -e; nosuch || echo "caught $?")
command_not_found_handle() { echo "$NOT_SET"; echo never; }
(set -u; nosuch; echo "unset $?") 2>/dev/null

#### the handler has its own EXIT trap and leaves the traps of the shell alone
command_not_found_handle() { trap 'echo inner' EXIT; echo body; exit 3; }
trap 'echo ERR $?' ERR
trap 'echo outer' EXIT
nosuch
unset -f command_not_found_handle
nosuch 2>/dev/null; echo last

#### an exported handler works in a child shell
command_not_found_handle() { echo "child $1"; return 6; }
export -f command_not_found_handle
/proc/$$/exe -c 'nosuch; echo $?'

#### a handler for missing commands that turns on tracing
## stdin
exec 2>&1
command_not_found_handle() { set -x; echo first; echo second; }
missing-command
