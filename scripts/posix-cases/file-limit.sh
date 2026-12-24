#### a loop stops at the file size limit and the subshell reports the signal
exec 2>/dev/null; ulimit -S -c 0
(ulimit -f 1; for i in {1..3000}; do echo $i; done > c; echo not reached); echo "$? $(wc -c < c)"; for i in {1..3000}; do echo $i; done > d; echo "$? $(wc -c < d)"

#### one long write stops at the limit too, also when it appends
exec 2>/dev/null; ulimit -S -c 0
(ulimit -f 1; printf %5000s x > e; echo not reached); echo "$? $(wc -c < e)"; printf %1000s x > f; (ulimit -f 1; printf %1000s x >> f; echo not reached); echo "$? $(wc -c < f)"

#### the limit counts file bytes only
exec 2>/dev/null; ulimit -S -c 0
(ulimit -f 1; printf %5000s x | wc -c; x=$(printf %5000s x); echo ${#x}; printf %5000s x > /dev/null; echo $?; echo small > g; cat g)

#### a limit can be raised again and ends with its subshell
exec 2>/dev/null; ulimit -S -c 0
(ulimit -S -f 1; ulimit -S -f unlimited; printf %5000s x > h; echo $?; wc -c < h); (ulimit -f 1); printf %5000s x > i; wc -c < i; f() { printf %5000s x; }; (ulimit -f 1; f > j; echo not reached); echo $?

#### limits are counted in blocks of 1024 bytes
ulimit -S -f 3; /bin/sh -c 'ulimit -f'; ulimit -f; ulimit -S -c 2 && ulimit -c; ulimit -S -c 0; exec 2>/dev/null; (head -c 9000 /dev/zero | /bin/cat > k); wc -c < k; (yes | head -c 9000 > l); wc -c < l
