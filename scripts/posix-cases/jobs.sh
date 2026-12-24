#### jobs lists running jobs with the current and the previous one marked
sleep 5 & sleep 6 | /bin/cat & { sleep 5; } > /dev/null 2>&1 & sleep 4 > out &
jobs; jobs -p | while read -r p; do kill "$p"; done; wait 2>/dev/null

#### jobs -p in a command substitution shows the jobs of the parent
sleep 5 & a=$!; sleep 5 & b=$!
set -- $(jobs -p); echo $# $(($1 == a)) $(($2 == b)); kill $(jobs -p); echo $?; wait $a; echo $?; wait $b; echo $?

#### jobs -p in a pipeline stage shows the jobs of the parent
sleep 5 & a=$!; sleep 5 & b=$!
jobs -p | wc -l; jobs -p | cat | wc -l; jobs -p | xargs kill; echo $?; wait $a; echo $?; wait $b; echo $?

#### counting running jobs with jobs -r
sleep 5 & sleep 5 & sleep 5 &
[ $(jobs -r | wc -l) -ge 3 ]; echo $?; [ $(jobs -r | wc -l) -ge 4 ]; echo $?; jobs -s | wc -l; kill $(jobs -p); wait

#### a throttle on jobs -r ends
for i in 1 2 3 4 5; do while [ $(jobs -r | wc -l) -ge 2 ]; do sleep .02; done; sleep .1 & done; wait; echo done

#### jobs -l adds the process id
sleep 5 & p=$!
jobs -l | { read -r id pid state rest; echo "$id" $((pid == p)) "$state" "$rest"; }; kill $p

#### the last of -l and -p decides the form, the last of -r and -s the filter
sleep 5 &
jobs -lp | wc -w; [ $(jobs -pl | wc -w) -gt 1 ]; echo $?; jobs -rs | wc -l; jobs -sr | wc -l; jobs -r -p | wc -l; kill $!

#### jobs with job specs
sleep 5 & cat < /dev/zero > /dev/null & sleep 6 &
jobs %1; jobs %+ %-; jobs %%; jobs %cat; jobs '%?dev'; jobs -p %1 %2 | wc -l; jobs -- %3; kill $(jobs -p)

#### jobs with a spec that names no job
sleep 5 &
jobs %9 2>/dev/null; echo $?; jobs %sl %nope 2>/dev/null; echo $?; jobs -p %9 2>/dev/null; echo $?; kill $!

#### jobs with a name that fits two jobs
sleep 5 & sleep 6 &
jobs %sleep 2>/dev/null; echo $?; kill $(jobs -p)

#### jobs with an unknown option
jobs -z 2>/dev/null; echo $?

#### jobs -n shows nothing while nothing changed
sleep 5 &
jobs > out; jobs -n; echo $?; jobs -n | wc -l; kill $!

#### jobs -n shows a new job one time
sleep 5 &
jobs -n; echo $?; jobs -n; echo $?; kill $!

#### a subshell in parentheses has no jobs of its parent
sleep 5 &
(jobs); echo $?; (jobs) | wc -l; (echo "[$(jobs)]"); x=$( (jobs) ); echo "[$x]"; { jobs; } | wc -l; f() { jobs; }; f | wc -l; jobs | wc -l; kill $!

#### a job of a finished subshell is not listed
(sleep 1 > /dev/null 2>&1 &); jobs; echo "[$(jobs)]"

#### nested command substitutions see the jobs of every shell around them
sleep 5 &
echo "$(echo "$(jobs)")"; x=$(sleep 1 > /dev/null & jobs); echo "$x"; jobs | wc -l; kill $!

#### jobs in a process substitution shows the jobs of the parent
sleep 5 & sleep 5 &
cat <(jobs); while read -r p; do kill "$p"; done < <(jobs -p); wait; echo end

#### jobs through eval, a function and a redirection
sleep 5 &
eval jobs; f() { jobs; }; f; jobs > out; cat out; builtin jobs; command jobs; kill $!

#### the text of a job keeps what was written
x=5; sleep $x 2>/dev/null & A=1 sleep "$x" &
jobs; kill $(jobs -p)

#### a job started in a subshell leaves $! alone
sleep 5 & p=$!
x=$(sleep .1 > /dev/null & echo hi); echo $(($! == p)); (sleep .1 &); echo $(($! == p)); true | { sleep .1 & }; echo $(($! == p)); kill $!

#### a signal reaches a command that has assignments in front of it
A=1 B="x y" sleep 5 & kill $!; wait $!; echo $?; x="a b"; A=$x env > out & wait $!; grep ^A= out
