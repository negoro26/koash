#### a background program whose redirect fails still has a pid and a status
true & old=$!; wait; /bin/cat < /nonexistent & p=$!; wait $p; echo "$?"; [ "$p" != "$old" ] && echo new pid
/bin/cat < /nonexistent 2> /dev/null & wait; echo "$?"

#### a background job shares the script's process group
g() { ps -o pgid= -p "$1" | tr -d ' '; }
sleep 1 & [ "$(g $!)" = "$(g $$)" ] && echo shared; kill $!; wait $! 2> /dev/null
{ sleep 1; } & [ "$(g $!)" = "$(g $$)" ] && echo shared; kill $!; wait $! 2> /dev/null
set -m; sleep 1 & [ "$(g $!)" = $! ] && echo own; kill $!; wait $! 2> /dev/null

#### setsid makes the background pid a group leader
setsid sh -c 'sleep 5 & sleep 5' & p=$!; sleep 0.3; kill -- "-$p"; echo "$?"; wait "$p"; echo "$?"

#### a background job ignores the interrupt key
sleep 0.6 & p=$!; sleep 0.3; kill -INT "$p"; wait "$p"; echo "$?"
{ sleep 0.6; echo end; } & p=$!; sleep 0.3; kill -INT "$p"; wait "$p"; echo "$?"

#### kill by job number reaches only the job
sleep 5 & sleep 5 & kill %1 %2; wait; echo alive

#### a regular expression inside parentheses in a condition
v=abc r=b; [[ ($v =~ ^a) ]] && echo 1; [[ x && (! $v || $v =~ ${r}) ]] && echo 2
[[ ($v =~ (a)(b)) && ( $v =~ $r ) ]] && echo "${BASH_REMATCH[0]}"; [[ (a\)b =~ \)) ]] && echo 3
