#### ulimit-applies-every-assignment-in-order
ulimit -n 100 -f 50; ulimit -n; ulimit -f

#### ulimit-show-then-show
ulimit -f -n | sed 's/[0-9]\{1,\}/N/'

#### tail-last-line-of-zero-length-readable-file
tail -n1 /proc/cpuinfo | wc -l
