#### a background program writes to a named pipe
mkfifo f; /bin/echo hi > f & cat < f; wait; echo done; /bin/cat < f & echo hi > f; wait; p=f; /bin/echo again > "$p" & cat f; wait $!; echo "$?"

#### programs joined by two named pipes
mkfifo f g; /bin/cat < f > g & echo x > f & cat g; wait; echo done

#### a program in a pipeline writes to a pipe the next one reads
mkfifo f; /bin/echo hi > f | cat f; /bin/cat < f | tr a-z A-Z & echo low > f; wait; echo "${PIPESTATUS[*]}"

#### standard error and append into a named pipe
mkfifo f; /bin/sh -c 'echo err >&2' 2> f & cat f; wait; /bin/echo more >> f & cat f; wait; /bin/sh -c 'echo o; echo e >&2; exit 4' &> f & cat f; wait $!; echo "$?"

#### a reader that is stopped before anyone writes
mkfifo f; /bin/cat < f & p=$!; sleep 0.2; kill $p; wait $p; echo "$?"

#### variables and functions stay as they are around it
mkfifo f; v=1; g() { echo "$1$v"; }; g a > f & cat f; X=2 /bin/sh -c 'echo $X' > f & cat f; wait; g b | cat
