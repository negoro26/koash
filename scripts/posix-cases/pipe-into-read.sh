#### read from an external program
/usr/bin/echo hi | read -r x; echo "read $?"
/usr/bin/echo hi | command read -r x; echo "command read $?"

#### is anything there from an external program
if /usr/bin/ls -A / | read -r; then echo nonempty; else echo empty; fi
if /usr/bin/true | read -r; then echo nonempty; else echo empty; fi

#### no final newline from an external program
/usr/bin/printf 'no newline' | read -r x; echo "no newline $?"

#### pipefail from an external program
set -o pipefail
/usr/bin/seq 5 | mapfile -t a; echo "mapfile $?"
/usr/bin/echo hi | /usr/bin/cat | read -r x; echo "two programs $?"
set +o pipefail

#### a redirect wins over the pipe from an external program
echo file > f
/usr/bin/true | read -r x < f; echo "redirected $?"

#### in lists from an external program
! /usr/bin/echo hi | read -r x; echo "negated $?"
/usr/bin/echo hi | read -r x && echo and

#### builtins that do not read from an external program
/usr/bin/echo hi | true; echo "true $?"
/usr/bin/echo hi | : ; echo "colon $?"
/usr/bin/echo hi | [ -p /dev/stdin ]; echo "test $?"
