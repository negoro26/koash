#### a value that holds an expansion is an arithmetic error and never runs
for y in '$(echo 7)' '`echo 7`' '$a' '1+$a' '${a}' 'a$a' '"$a"' '(echo 7)'; do
  a=7; r=none
  (echo $((y)); echo no); (((v = y + 1)); echo "$?"); (let "v = y"; echo "$?")
  ([[ $y -eq 7 ]]; echo "$?"); (declare -i n; n=y; echo "n=$n"); ([ 1 -eq "$y" ]; echo "$?")
  (s=abcdefghij; echo "${s:y}"); (b=(1 2); echo "${b[y]}")
done 2>/dev/null

#### a subscript inside a value is still expanded
i=1; a=(5 6 7); y='a[$i]'; echo $((y)) $((y + 1)); z='a[i+1]'; echo $((z))

#### variables that name each other stop at the recursion limit, also through a syntax error
(b=x; x=b; echo $((x)); echo next) 2>/dev/null; echo "rc $?"
(b='x z'; x='b?'; ((x)); echo "rc $?") 2>/dev/null
(b='x z'; x='b?'; echo $((x ? 6 : 4)); echo next) 2>/dev/null; echo "rc $?"

#### let runs what comes before a bad operand
let 'p = 1, q = $x' 2>/dev/null; echo "rc $? p=$p q=$q"
x=3; let 'r=$x+1' 2>/dev/null; echo "rc $? r=$r"
