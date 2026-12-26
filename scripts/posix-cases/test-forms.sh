#### test file operators
echo data > file; : > empty; : > exec; chmod 755 exec; mkdir sub; ln -s file link; ln -s nowhere dangling; mkfifo fifo
for m in 4644:setuid 2644:setgid 1644:sticky; do : > ${m#*:}; chmod $m ${m#*:} 2>/dev/null || chmod ${m%:*} ${m#*:}; done
for f in file empty exec sub link dangling fifo setuid setgid sticky missing '' ./sub/../file /dev/null; do
  printf '%s:' "$f"
  for op in a e f d h L b c p S s r w x O G u g k; do [ -$op "$f" ] && printf %s $op; done
  echo
done

#### test for a file changed since it was read
: > f; touch -a -d '-1 hour' f; [ -N f ]; echo $?; touch -a -d '+1 hour' f; [ -N f ]; echo $?; [ -N missing ]; echo $?

#### test on a socket
python3 -c 'import socket; socket.socket(socket.AF_UNIX).bind("sock")'
[ -S sock ]; echo $?; [ -f sock ]; echo $?

#### test string variable and terminal operators
set_var=1; set -f
for v in '' x; do [ -z "$v" ]; echo $?; [ -n "$v" ]; echo $?; done
[ -v set_var ]; echo $?; [ -v other ]; echo $?; [ -o noglob ]; echo $?; [ -o errexit ]; echo $?
exec 3< /dev/null; [ -t 3 ]; echo $?; [ -t 99 ]; echo $?

#### test string and integer comparisons
for a in a b abd abe Z; do for b in a b abd abe Z; do
  for op in = == != '<' '>'; do [ "$a" "$op" "$b" ] && printf '%s ' "$a$op$b"; done
done; done; echo
for a in 5 ' 5 ' +5 -3 9 10; do for b in 5 09 10 2; do
  for op in -eq -ne -lt -le -gt -ge; do [ "$a" $op "$b" ] && printf '%s ' "$a$op$b"; done
done; done 2>/dev/null; echo
for v in x '1 2' ''; do [ "$v" -eq 1 ]; echo $?; [ 1 -eq "$v" ]; echo $?; done

#### test file ages and identity
echo a > older; echo b > newer; touch -d '-1 hour' older; ln older same
for op in -nt -ot -ef; do for a in older newer same missing; do for b in older newer same gone; do
  [ $a $op $b ] && echo "$a $op $b"
done; done; done

#### test decides by the number of arguments
touch file
t() { test "$@"; echo "$? $*"; }
t; t ''; t x; t -n; t !; t ! x; t ! ''; t -n x; t -z ''; t -f file; t -f missing; t x y
t x -a y; t '' -a x; t x -o ''; t '' -o ''; t 5 -eq 5; t 5 -eq x; t ! -n ''; t ! 5 -eq 5; t ! '' -eq x
t '(' x ')'; t '(' '' ')'; t '(' -n x ')'; t '(' a b ')'

#### test precedence parentheses and errors
t() { test "$@"; echo "$? $*"; }
t t -o t -a ''; t t -a '' -o ''; t '(' t -o '' ')' -a ''; t ! '' -o t; t ! t -a ''; t ! '' -o t -a t
t t -a y -o z; t '' -a y -o z; t '' -a '' -o t; t ! ! t; t ! ! ''
t a = b c; t '(' x; t x -a; t -f; t a b c d; t x y z; t t -o t -a f extra; t t -a y -o; t '(' x -a y

#### test with an operator at the end of a long expression
## koa-divergence: bash reads the last -n as a plain string, koa asks for its operand
## koa-stdout: 2
## koa-status: 0
test t -a y -o -n; echo $?
