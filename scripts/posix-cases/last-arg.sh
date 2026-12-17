#### $_ is the last argument of the previous simple command
echo a b; echo "[$_]"
echo one; echo "[$_]"

#### $_ is the command name when there are no arguments
true; echo "[$_]"

#### $_ is the last argument after expansion
set -- x y z
echo "$@"; echo "[$_]"
v='p q'
echo $v; echo "[$_]"

#### $_ follows builtins, functions and assignment prefixes
f() { echo "in f: [$_]"; }
: start
f 1 2; echo "[$_]"
x=1 y=2 echo q; echo "[$_]"
set -- p q; echo "[$_]"
export FOO=1; echo "[$_]"

#### $_ is empty after an assignment-only command
echo before; x=1; echo "[$_]"

#### a pipeline, subshell or compound command leaves $_ alone
echo keep; echo hi | cat >/dev/null; echo "[$_]"
echo keep2; ( echo inner ) >/dev/null; echo "[$_]"
echo keep3; [[ a == a ]]; echo "[$_]"

#### an executed program sees its own full path in _
/usr/bin/printenv _
printenv _
sh -c 'echo $_'
sh -c 'echo $_' arg0 | cat
