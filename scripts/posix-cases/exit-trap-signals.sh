#### a signal that ends the shell runs the EXIT trap first
exec 2>/dev/null
for sig in TERM INT HUP; do
  /proc/$$/exe -c 'trap "echo trap \$?" EXIT; kill -'$sig' $$; echo never'; echo "$sig $?"
  /proc/$$/exe -c 'trap "echo trap; exit 5" EXIT; f() { return 7; }; f; kill -'$sig' $$; echo never'; echo "$sig $?"
done

#### TERM and HUP do not wait for a program in the foreground
exec 2>/dev/null
/proc/$$/exe -c 'trap "echo trap \$?" EXIT; (exit 3); sh -c "kill -TERM \$PPID; sleep 0.3"; echo never'; echo "$?"
/proc/$$/exe -c 'trap "echo trap" EXIT; sh -c "kill -HUP \$PPID; sleep 0.3" | cat; echo never'; echo "$?"

#### INT ends the shell only when the program in the foreground died of it
exec 2>/dev/null
/proc/$$/exe -c 'trap "echo trap \$?" EXIT; sh -c "kill -INT \$PPID; sleep 0.1; exit 4"; echo "after $?"'; echo "$?"
/proc/$$/exe -c 'trap "echo trap \$?" EXIT; sh -c "kill -INT \$PPID; kill -INT \$\$"; echo never'; echo "$?"

#### nothing runs with the output of a substitution that a signal cut short
exec 2>/dev/null
cat > cut.sh <<'X'
trap 'echo trap' EXIT
cut() { sh -c "kill -TERM $$; sleep 0.3"; }
case $1 in
  test) if [ -z "$(cut)" ]; then echo EMPTY; fi ;;
  word) echo "[$(cut)]" ;;
  loop) for i in $(cut) more; do echo "$i"; done ;;
  redir) echo text > "$(cut)out" ;;
  assign) x=$(cut); echo "x=$x" ;;
esac
echo never
X
for how in test word loop redir assign; do /proc/$$/exe cut.sh $how; echo "$how $?"; done
ls

#### TERM ends loops, read and wait
exec 2>/dev/null
/proc/$$/exe -c 'trap "echo trap" EXIT; sh -c "sleep 0.1; kill -TERM $$" & while :; do :; done'; echo "loop $?"
/proc/$$/exe -c 'trap "echo trap" EXIT; sh -c "sleep 0.1; kill -TERM $$" & for ((;;)); do ((i++)); done'; echo "arith $?"
mkfifo pipe
/proc/$$/exe -c 'trap "echo trap" EXIT; sh -c "sleep 0.1; kill -TERM $$" & read -r x <> pipe; echo never'; echo "read $?"
/proc/$$/exe -c 'trap "echo trap" EXIT; sh -c "sleep 0.1; kill -TERM $$" & sleep 1 & wait; echo never'; echo "wait $?"
/proc/$$/exe -c 'trap "echo trap" EXIT; sh -c "sleep 0.1; kill -TERM $$" & cat <> pipe >&2; echo never'; echo "cat $?"

#### a background subshell runs its EXIT trap when a signal ends it
exec 2>/dev/null
(trap 'echo inner' EXIT; sh -c 'kill -TERM $PPID; sleep 0.3'; echo never) & wait $!; echo "$?"
{ trap 'echo group' EXIT; sh -c 'kill -HUP $PPID; sleep 0.3'; echo never; } & wait $!; echo "$?"

#### the EXIT trap still controls the jobs of the shell
exec 2>/dev/null
/proc/$$/exe -c 'trap "kill -0 \$job && touch alive; kill -TERM \$job; wait \$job; [ \$? = 143 ] && touch waited" EXIT; sleep 1 & job=$!; kill -TERM $$'; echo "$?"
ls

#### a second signal ends the EXIT trap
exec 2>/dev/null
/proc/$$/exe -c 'trap "echo one; kill -TERM \$\$; echo never" EXIT; kill -TERM $$'; echo "$?"
/proc/$$/exe -c 'trap "echo one; kill -TERM \$\$; echo never" EXIT'; echo "$?"

#### traps for signals and for EXIT together
exec 2>/dev/null
/proc/$$/exe -c 'trap "echo exit" EXIT; trap "echo term" TERM; kill $$; trap - TERM; kill $$; echo never'; echo "$?"
/proc/$$/exe -c 'trap "echo exit" EXIT; trap - EXIT; kill $$; echo never'; echo "$?"
/proc/$$/exe -c 'trap "" EXIT; kill $$; echo never'; echo "$?"
/proc/$$/exe -c 'trap "echo exit" EXIT; trap "" TERM; kill $$; echo alive'; echo "$?"
(trap '' INT; /proc/$$/exe -c 'trap "echo exit" EXIT; kill -INT $$; echo alive'); echo "$?"

#### a script on stdin runs its EXIT trap
exec 2>/dev/null
printf '%s\n' 'trap "echo trap" EXIT' 'kill -TERM $$' 'echo never' | /proc/$$/exe; echo "${PIPESTATUS[1]}"

#### an EXIT trap in a command substitution
x=$(trap 'echo captured' EXIT; exit 0); echo "[$x] $?"
x=$(trap 'echo captured' EXIT; echo body); echo "[$x]"
x=`trap 'echo captured $?' EXIT; exit 4`; echo "[$x] $?"
x=$(trap 'echo out' EXIT; echo "$(trap 'echo in' EXIT; echo a)"); echo "[$x]"
x=$(set -e; trap 'echo status $?' EXIT; false; echo never); echo "[$x] $?"
x=$(trap 'exit 8' EXIT; false); echo "$?"
x=$(trap 'echo own' EXIT; : $BASHPID); echo "[$x]"
cat <(echo "$(trap 'echo nested' EXIT; echo b)")
trap 'echo main' EXIT
x=$(echo q); echo "[$x]"

#### read takes one line and leaves the rest of stdin to the next program
printf 'a\nb\nc\n' | /proc/$$/exe -c 'read -r x; echo "x=$x"; /bin/cat'
printf 'a\nb\nc\n' > lines
/proc/$$/exe -c 'read -r x; echo "x=$x"; /usr/bin/head -n 1; read -r y; echo "y=$y"' < lines
