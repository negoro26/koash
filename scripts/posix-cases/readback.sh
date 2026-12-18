#### readback declare -p output sources back at top level
x=1; y='a b'; z="it's"
declare -p x y z > out.txt
unset x y z
source ./out.txt
echo "$x|$y|$z"
declare -p x y z

#### readback typeset -p and declare -x -p output sources back at top level
v='$HOME `id`'; export v
typeset -p v > t.txt
declare -x -p v > u.txt
unset v
source ./t.txt
echo "$v"
unset v
source ./u.txt
echo "$v"
env | grep '^v=' | wc -l

#### readback sourced declare stays local inside a function
f() { source ./l.txt; echo "in:$q"; }
echo 'declare q=inner' > l.txt
q=outer
f
echo "out:$q"

#### readback export -p NAME is export NAME and prints nothing
v=1; export -p v; echo rc=$?
/usr/bin/env | grep '^v='
export -p w=3; echo rc=$?; echo $w
/usr/bin/env | grep '^w='
export -p nosuchvar; echo rc=$?
declare -p nosuchvar

#### readback readonly -p NAME is readonly NAME and prints nothing
r=1; readonly -p r; echo rc=$?
declare -p r
readonly -p q=5; echo rc=$?; echo $q
(q=6) 2>/dev/null; echo rc=$?
readonly -p nosuchvar; echo rc=$?
declare -p nosuchvar

#### readback export -p lists exported variables in a form that sources back
v='x y'; export v
export -p | grep -a '^declare -x v=' > e.txt
unset v
source ./e.txt
echo "$v"
/usr/bin/env | grep '^v='

#### readback readonly -p lists readonly variables in a form that sources back
r='a$b `c`'; readonly r
readonly -p | grep -a '^declare -r r=' > ro.txt
cat ro.txt
(unset r 2>/dev/null; source ./ro.txt; echo "$r")

#### readback declare export and readonly reject names followed by text
declare 'a$b'; echo rc=$?
declare 'a b=1'; echo rc=$?
declare 'a-b=1'; echo rc=$?
export 'a$b=1'; echo rc=$?
export 'x y'; echo rc=$?
readonly 'a$b'; echo rc=$?
readonly 'a b=1'; echo rc=$?
declare -p | grep '^declare -- a' | wc -l

#### readback names that are valid still assign
declare a1=1 b_2+=x c; echo "$a1 $b_2 ${c-unset}"
export e1=1 e2; echo "$e1 ${e2-unset}"
readonly r1=1; echo "$r1"
