#### a program that starts its own process group is waited for and keeps its status
timeout 5 true; echo $?; timeout .2 sleep 5; echo $?; timeout 5 sh -c 'exit 7'; echo $?

#### in a pipeline, a subshell and a substitution
timeout .2 sleep 5 | cat; echo "${PIPESTATUS[*]}"; echo a | timeout 5 cat; echo "${PIPESTATUS[*]}"
(timeout 5 sh -c 'exit 4'); echo $?; x=$(timeout 5 sh -c 'echo in; exit 5'); echo "$x $?"
timeout 5 sh -c 'exit 2' | timeout 5 sh -c 'cat; exit 3' | timeout 5 cat; echo "${PIPESTATUS[*]}"

#### in the background
timeout 5 sh -c 'sleep .2; exit 6' & wait $!; echo $?
timeout 5 sh -c 'sleep .2; exit 6' & wait -n; echo $?
timeout 5 sh -c 'sleep .3; echo late' & wait; echo end

#### with errexit, a condition and a loop
(set -e; timeout 5 false; echo no); echo $?
if timeout 5 true; then echo yes; fi; timeout 5 false || echo or
for i in 1 2 3; do timeout 5 sh -c "exit $i"; echo $?; done

#### setsid and a program that changes its group itself
setsid sh -c 'exit 3'; echo $?; setsid -w sh -c 'exit 5'; echo $?
python3 -c 'import os,sys; os.setpgid(0,0); sys.exit(9)'; echo $?
