#### declare-inside-function-is-local
f() { declare ev=3; declare -i n=3; n+=2; echo "$n"; }
f
echo "[$ev][$n]"

#### assignment-prefix-applies-to-eval
x=1
x=2 eval 'echo $x'
echo $x

#### shift-out-of-range-is-silent
shift
echo "rc=$?"

#### readonly-assignment-aborts-rest-of-line
readonly ro=1; ro=2; echo same-line
echo next-line
echo "$ro"

#### err-trap-fires-once-for-failing-function
trap 'echo err-trap' ERR
f() { false; }
f
echo after

#### return-trap-runs-when-function-returns
f() { trap 'echo f-trap' RETURN; echo in-f; }
f
echo after

#### signal-trap-on-self-kill
trap 'echo got-usr1' USR1
kill -USR1 $$
echo after

#### time-keyword-times-a-command
time echo timed 2>/dev/null
echo "rc=$?"

#### printf-strftime-conversion
## koa-divergence: printf %(...)T needs libc strftime; use date +FORMAT
printf '%(%Y)T\n' 0

#### umask-prints-and-sets-mask
umask 022
umask
umask 077
umask

#### getopts-optind-starts-at-one
echo "$OPTIND"
set -- -ab val rest
while getopts "ab:" opt; do echo "opt=$opt arg=${OPTARG-} ind=$OPTIND"; done
echo "rest: ${*:$OPTIND}"

#### builtin-prefix-skips-functions
echo() { printf 'fn\n'; }
echo plain
builtin echo via-builtin

#### process-substitution-feeds-while-loop
while read -r l; do echo "got $l"; done < <(printf 'a\nb\n')
diff <(printf '1\n2\n') <(printf '1\n3\n') > /dev/null
echo "rc=$?"

#### shopt-dotglob-toggles-hidden-files
touch .hid vis
shopt -s dotglob
echo .h*
echo *
shopt -u dotglob
echo *

#### declare-case-attributes
declare -u up=abc
declare -l lo=ABC
echo "$up $lo"
up=again
echo "$up"

#### read-timeout-flag
read -t 0.01 v < /dev/null
echo "rc=$?"

#### hash-builtin-exists
hash -r
echo "rc=$?"
hash echo 2>/dev/null
echo "rc=$?"

#### dirs-prints-stack-on-one-line
pushd /tmp > /dev/null
pushd / > /dev/null
dirs | wc -l
popd > /dev/null
dirs | wc -l

#### ls-missing-file-status
ls nonexistent-file 2>/dev/null
echo "rc=$?"

#### exit-non-numeric-argument-does-not-exit
exit abc 2>/dev/null
echo "still running rc=$?"
exit 3

#### exit-too-many-arguments-does-not-exit
exit 5 6 2>/dev/null
echo "rc=$?"

#### exit-overflowing-argument-is-not-numeric
exit 99999999999999999999 2>/dev/null
echo "rc=$?"

#### times-prints-two-lines-of-cpu-times
times | sed 's/[0-9]/N/g'

#### printf-malformed-time-conversion-prints-literally
printf '%(T\n' 2>/dev/null
printf 'a%(b)\n' 2>/dev/null
printf '%5(T\n' 2>/dev/null
printf '%('; echo " rc=$?"
