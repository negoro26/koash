#### brace-expansion-precedes-parameter-expansion
a=hello
printf '<%s>' $a{a,b}
echo
printf '<%s>' {a,$a}x
echo

#### brace-expansion-with-empty-variable-suffix
e=''
printf '<%s>' x$e{a,b}'$a'
echo

#### brace-expansion-merges-prefix-into-variable-name
v=1 vx=2 vy=3
echo $v{x,y}
echo ${v}{x,y}
