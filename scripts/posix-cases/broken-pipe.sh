#### builtin-loop-into-head
while true; do echo x; done | head -1; echo ${PIPESTATUS[@]}

#### printf-loop-into-head
while true; do printf 'line\n'; done | head -2; echo ${PIPESTATUS[@]}

#### counting-loop-into-head
for i in $(seq 100000); do echo $i; done | head -2; echo ${PIPESTATUS[@]}

#### external-yes-into-head
yes | head -1; echo ${PIPESTATUS[@]}

#### external-seq-into-head
seq 1 1000000 | head -1; echo ${PIPESTATUS[@]}

#### stderr-loop-into-head
while true; do echo x >&2; done 2>&1 | head -1; echo ${PIPESTATUS[@]}

#### function-loop-into-head
emit() { echo "$1"; }
while true; do emit y; done | head -1; echo ${PIPESTATUS[@]}

#### nested-loops-into-head
while true; do for i in 1 2 3; do echo $i; done; done | head -2; echo ${PIPESTATUS[@]}

#### pipeline-continues-after-broken-pipe
while true; do echo x; done | head -1 > /dev/null
echo after
