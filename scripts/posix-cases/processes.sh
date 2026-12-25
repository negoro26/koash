#### exec in a pipeline stage replaces only that stage
echo hi | exec cat; echo "last $?"
exec echo a | cat; echo "first $?"
echo b | exec cat | cat; echo "middle $?"
echo c | exec sh -c 'cat; exit 3'; echo "status $? ${PIPESTATUS[*]}"
exec sh -c 'exit 4' | cat; echo "status ${PIPESTATUS[*]}"

#### exec of a missing program in a pipeline stage leaves the shell alone
echo hi | exec no_such_program_here 2>/dev/null; echo "last $?"
exec no_such_program_here 2>/dev/null | cat; echo "first ${PIPESTATUS[*]}"

#### exec inside a group, a function or a subshell of a stage
echo a | { exec cat; echo never; }; echo "group $?"
f() { exec cat; echo never; }
echo b | f; echo "function $?"
echo c | (exec cat; echo never); echo "subshell $?"
(exec echo d; echo never); echo "alone $?"
x=$(exec echo e; echo never); echo "$x"

#### exec in a background job replaces only the job
exec echo a & wait; echo "one $?"
{ exec echo b; echo never; } & wait; echo "group $?"
echo c | exec cat & wait; echo "pipeline $?"
exec no_such_program_here 2>/dev/null & wait $!; echo "missing $?"

#### exec redirections in a stage stay in the stage
exec > out | cat; echo shown; test -e out && cat out

#### exec -a sets the name of the program
(exec -a NAME sh -c 'echo "$0"')
(exec -aNAME sh -c 'echo "$0"')
(exec -a '' sh -c 'echo "[$0]"')
(command exec -a N sh -c 'echo "$0"')
exec -a N sh -c 'echo "$0"' | cat
exec -a LAST sh -c 'echo "$0"'
echo never

#### exec -c empties the environment
export KEPT=1
(exec -c env); echo "$?"
(OTHER=2 exec -c env); echo "$?"
(exec -c -a N sh -c 'echo "$0 [$KEPT]"')

#### exec -l puts a dash before the name
(exec -l sh -c 'echo "$0"')
(exec -l /bin/sh -c 'echo "$0"')
(exec -la foo sh -c 'echo "$0"')
(exec -cl sh -c 'echo "$0"')
(exec -l -a -q sh -c 'echo "$0"')

#### exec options without a program, and wrong ones
exec -a foo; echo $?
exec --; echo $?
exec -c; echo $?
exec -z foo 2>/dev/null; echo $?
exec -a 2>/dev/null; echo $?
echo hi | exec -z foo 2>/dev/null; echo $?
(exec -- echo hi)
exec -a foo > out; echo kept; exec cat out >&2

#### $$ and PPID name the main shell everywhere
main=$$ parent=$PPID
same() { [ "$$ $PPID" = "$main $parent" ] && echo same || echo "differs in $1"; }
same shell
(same subshell)
echo "$(same substitution)"
same stage | cat
echo x | { read -r _; same last; }
same job & wait
(same "background subshell") & wait
( (same nested) & wait ) & wait
{ same group | cat; } & wait
cat <(same process)

#### a signal from a background subshell reaches the main shell
trap 'echo got' INT
(kill -INT $$) & wait $!
trap 'echo usr' USR1
(kill -USR1 $$) | cat
sh -c 'kill -USR1 $PPID'
echo end

#### a trapped signal ends wait with its status
trap 'echo got' USR1
sleep 5 & job=$!
(sleep .2; kill -USR1 $$) &
wait "$job"; echo $?
(sleep .2; kill -USR1 $$) &
wait; echo $?
kill "$job"; wait "$job"; echo $?

#### a trapped signal waits for the running command
trap 'echo got' TERM
(sleep .1; kill $$) &
sh -c 'sleep .4; echo done'
echo after; trap - TERM

#### exit in a signal trap ends a loop
trap 'echo bye; exit 3' TERM
(sleep .1; kill $$) &
while :; do :; done
echo never

#### traps in a background subshell run
( trap 'echo fired > m' TERM; : > r; sleep .5 ) & p=$!
until [[ -e r ]]; do sleep .05; done
kill -TERM $p; wait $p; echo $?; cat m

#### a trap in a background subshell can end it
( trap 'echo clean; exit 7' TERM; : > r; sleep .4; echo never ) & p=$!
until [[ -e r ]]; do sleep .05; done
kill $p; wait $p; echo $?
{ trap 'echo two' USR2; : > s; sleep .4; echo rest; } & p=$!
until [[ -e s ]]; do sleep .05; done
kill -USR2 $p; wait $p; echo $?

#### a subshell does not run the traps of its parent
trap 'echo parent' USR1
( : > r; sleep 5 ) > /dev/null 2>&1 & p=$!
until [[ -e r ]]; do sleep .05; done
kill -USR1 $p; wait $p 2>/dev/null; echo $?
(kill -USR1 $$; echo inner); echo outer

#### an ignored signal is ignored by programs too
exec 2>/dev/null
trap '' USR1
sh -c 'kill -USR1 $$; echo alive'
(sh -c 'kill -USR1 $$; echo alive')
trap - USR1
(sh -c 'kill -USR1 $$; echo alive'); echo $?

#### a trap set in a subshell ends with it
exec 2>/dev/null
(trap 'echo in' USR1; kill -USR1 "$BASHPID"; echo done)
(trap '' USR1; sh -c 'kill -USR1 $$; echo ignored')
sh -c 'kill -USR1 $$; echo alive'; echo $?

#### BASHPID differs in every subshell
[ "$BASHPID" = "$$" ] && echo main
(  [ "$BASHPID" = "$$" ] || echo subshell )
x=$([ "$BASHPID" = "$$" ] || echo substitution); echo "$x"
{ [ "$BASHPID" = "$$" ] || echo job; } & wait
{ [ "$BASHPID" = "$$" ] || echo stage; } | cat
f() { [ "$BASHPID" = "$$" ] || echo "$1"; }
f never; (f function); x=$(f "in substitution"); echo "$x"
a=$BASHPID; b=$(echo "$BASHPID"); c=$(echo "$BASHPID")
[ "$a" != "$b" ] && [ "$b" != "$c" ] && echo distinct

#### kill BASHPID ends only the subshell
exec 2>/dev/null
(kill "$BASHPID"; sleep 2; echo never); echo $?
x=$(echo start; kill -KILL "$BASHPID"; sleep 2; echo never) 2>/dev/null; echo "$? $x"

#### a subshell that names BASHPID keeps its state
v=1; arr=(a 'b c'); set -- p q
(echo "${arr[1]} $2 $v"; v=2; : "$BASHPID"; exit 5); echo "$? $v"
x=$(cat <<E
$v ${BASHPID:+set}
E
); echo "$x"
(trap 'echo bye' EXIT; : "$BASHPID") > out; cat out
set -e; (: "$BASHPID"; false; echo goes on) || echo never
(: "$BASHPID"; false; echo never); echo never

#### a subshell that names BASHPID keeps descriptors and here-documents
exec 5>out; (echo five >&5; : "$BASHPID"); cat out
(cat <<E; : "$BASHPID"; cat <<F
one
E
two
F
)
(echo six >&7; : "$BASHPID") 7>seven; cat seven
x=`[ $BASHPID = $$ ] || echo differs`; echo "$x"

#### a stage and a background job use the descriptors of the shell
exec 5>out 6<<<'six'
{ echo stage >&5; read -r l <&6; echo "$l"; } | cat
{ echo job >&5; } & wait
f() { echo function >&5; }; f | cat
{ exec 5>&-; echo lost >&5; } 2>/dev/null & wait $!; echo $?
cat out

#### a CHLD trap runs once for each ended child
trap 'echo child' CHLD
/bin/true; echo 1
sh -c 'exit 3' | /bin/true; echo 2
x=$(echo a); echo 3
(:); echo 4
sleep .1 & sleep .2 & wait; echo 5
/bin/true & /bin/true & /bin/true & wait; echo 6
sleep .1 & wait $!; echo "7 $?"
(/bin/true & wait); echo 8
/bin/true & sleep .2; echo 9
no_such_program_here 2>/dev/null; echo 10

#### a CHLD trap sees the end of each job while wait runs
trap 'echo child' CHLD
{ sleep .5; echo late; } & { sleep .1; echo early; } & wait; echo done

#### a CHLD trap keeps the status and does not call itself
trap 'echo "child $?"' CHLD
sh -c 'exit 3'; echo $?
sh -c 'sleep .2; exit 4' & wait $!; echo $?
trap - CHLD; /bin/true; echo quiet
trap 'echo again; /bin/true' CHLD
/bin/true; echo end; trap - CHLD
kill -CHLD $$; echo "$?"

#### wait does not wait for a disowned job
( sleep .3; echo late > f ) & j=$!
disown $j; wait $j; echo $?; test -e f || echo running
wait -n $j; echo $?; wait %1 2>/dev/null; echo $?
sleep .3 & disown; wait $!; echo $?

#### disown -a and -r forget the process ids
sleep .3 & disown -a; wait $! 2>/dev/null; echo $?
sleep .3 & disown -r; wait $! 2>/dev/null; echo $?
sleep .3 & disown -h; wait $!; echo $?
