#### an operand that is no pid and no job is an error of its own
for w in '' abc 1x -5 ' 1' 99999999999999999999; do wait -- "$w" 2>/dev/null; echo "[$w] $?"; done

#### a pid or job this shell does not have
for w in 0 1 99999999 %9; do wait "$w" 2>/dev/null; echo "[$w] $?"; done

#### the last operand decides
sleep 0 & p=$!; wait '' "$p" 2>/dev/null; echo $?; wait "$p" '' 2>/dev/null; echo $?; wait '' 1 2>/dev/null; echo $?

#### wait -n with an operand that is no pid
wait -n '' 2>/dev/null; echo $?; wait -n abc 2>/dev/null; echo $?

#### a job named by a sign, its command or a part of it
sleep 0 & wait %%; echo $?; (exit 3) & wait %+; echo $?; (exit 4) & sleep .2; wait %+; echo $?
sleep .3 & (sleep .3; exit 5) & wait %-; echo $?; wait %+; echo $?
sleep .31 & wait %sleep; echo $?; sleep .32 & wait %?.32; echo $?
wait %nope 2>/dev/null; echo $?; wait %+ 2>/dev/null; echo $?
