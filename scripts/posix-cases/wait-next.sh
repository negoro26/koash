#### wait -n returns jobs in the order they finish
(sleep .4; exit 3) & (exit 4) & (sleep .2; exit 5) &
wait -n; echo $?; wait -n; echo $?; wait -n; echo $?; wait -n; echo $?

#### wait -n with no jobs
wait -n; echo $?; v=x; wait -n -p v; echo $? "${v-unset}"

#### wait -n returns jobs that are already done, each one time
(exit 4) & sleep .1; (exit 5) & sleep .1
wait -n; echo $?; wait -n; echo $?; wait -n; echo $?

#### wait -n -p names the job
(exit 4) & a=$!; (sleep .2; exit 5) & b=$!
wait -n -p v; echo $? $((v == a)); wait -np v; echo $? $((v == b)); wait -n -p v; echo $? "${v-unset}"

#### wait -n with process ids waits only for those
(exit 4) & (sleep .2; exit 5) & p=$!
wait -n $p; echo $?; wait -n; echo $?; wait -n; echo $?

#### wait -n with a job number
(exit 4) & wait -n %1; echo $?
wait -n %9 2>/dev/null; echo $?

#### wait -n with ids that are not jobs
(exit 4) & p=$!
wait -n nope 2>/dev/null; echo $?; wait -n $$ 2>/dev/null; echo $?; wait -n nope $p 2>/dev/null; echo $?
wait -n -p v nope 2>/dev/null; echo $? "${v-unset}"

#### a list of ids with one already reported returns it again
(exit 4) & a=$!; (sleep .1; exit 5) & b=$!
wait -n $a $b; echo $?; wait -n $b $a; echo $?; wait $b; echo $?

#### a status stays available to wait after wait -n
(exit 4) & p=$!; wait -n; echo $?; wait $p; echo $?; wait -n; echo $?

#### a job collected by wait is not returned by wait -n
(sleep .1; exit 4) & p=$!; wait $p; echo $?; wait -n; echo $?
(sleep .1; exit 5) & wait; echo $?; wait -n; echo $?

#### wait -p without -n
(exit 4) & p=$!; (exit 5) & q=$!
wait -p v $p $q; echo $? $((v == q)); wait -p v $p; echo $? $((v == p)); wait -p v; echo $? "${v-unset}"

#### wait -p with an array element
declare -A m; (exit 4) & p=$!; wait -n -p 'm[k]' $p; echo $? $((m[k] == p))

#### wait -p with names it cannot set
(exit 4) & wait -n -p 1x 2>/dev/null; echo $?; readonly r=1; wait -n -p r 2>/dev/null; echo $?; wait -n; echo $?
wait -p 2>/dev/null; echo $?; wait -x 2>/dev/null; echo $?

#### wait -f
(exit 4) & wait -f $!; echo $?; (exit 6) & wait -fn; echo $?; wait --; echo $?

#### wait -n in a subshell does not see the jobs of the parent
sleep .3 & p=$!
(wait -n; echo $?); (wait -n $p 2>/dev/null; echo $?); (wait $p 2>/dev/null; echo $?)
((SECONDS = 0)); (wait); echo $SECONDS
(  (exit 7) & wait -n; echo $?; wait -n; echo $? )
wait -n; echo $?

#### a job of a subshell is not a job of the parent
( (sleep .1; exit 3) & ); wait -n; echo $?

#### wait -n in a function, a pipeline and a command substitution
f() { local v; (exit 7) & wait -n -p v; echo $? ${v:+set}; }; f; echo "${v-unset}"
g() { wait -n; }; (exit 8) & g; echo $?
{ (exit 9) & wait -n; echo $?; } | cat
echo "$( (exit 10) & wait -n; echo $?)"

#### wait -n with pipelines and signals
false | (exit 6) & wait -n; echo $?
sleep 5 & p=$!; kill $p; wait -n; echo $?

#### wait -n and set -e
(set -e; (exit 4) & wait -n; echo no); echo $?
(exit 4) & wait -n || echo "or $?"; (exit 0) & if wait -n; then echo yes; fi

#### a pool of jobs
running=0; sum=0; total=0
for i in 1 2 3 4 5 6 7 8 9; do
  (exit $i) &
  if ((++running >= 3)); then wait -n; ((sum += $?, running--, total++)); fi
done
while wait -n; s=$?; ((s != 127)); do ((sum += s, total++)); done
echo $sum $total

#### more jobs than a small table holds
for ((i = 0; i < 150; i++)); do (exit 1) & done
sleep .3; n=0
while wait -n; (($? != 127)); do ((n++)); done; echo $n
