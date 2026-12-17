#### function names accept hyphens dots colons and digits
my-func() { echo hyphen "$@"; }
a.b() { echo dot "$@"; }
x:y() { echo colon; }
function z-z { echo keyword; }
function w.w() { echo keyword-parens; }
123() { echo digits; }
my-func 1 2; a.b; x:y; z-z; w.w; 123
f=my-func; $f via-var
for n in my-func a.b x:y z-z w.w 123; do type -t $n; done
command -v my-func a.b

#### function names with punctuation can be queried and unset
my-func() { :; }
a.b() { :; }
declare -F my-func > /dev/null; echo $?
declare -F a.b > /dev/null; echo $?
declare -F nope > /dev/null 2>&1; echo $?
unset -f my-func
type -t my-func 2> /dev/null; echo $?
a.b; echo $?
unset -f a.b
a.b 2> /dev/null; echo $?

#### function names with punctuation recurse and shadow commands
cat-it() { echo shadowed; }
cat-it
count-down() { [ "$1" -gt 0 ] || { echo liftoff; return; }; echo "$1"; count-down $(($1 - 1)); }
count-down 3
my.echo() { echo "[$*]"; }
my.echo a b | /usr/bin/tr a-z A-Z
