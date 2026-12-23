#### a dollar part joins the arithmetic as text in every context
x=1+2; s=abcdefghijklm; a=(0 1 2 3 4 5 6 7 8 9 10)
echo $(($x*3)) $[$x*3] ${s:$x*3} ${s:0:$x*3} ${s:$x*2:$x} ${a[$x*3]} ${a[@]:$x*3:2}
for ((i=$x*3; i<$x*4; i+=$x-2)); do echo "i $i"; done
[[ 7 -eq $x*3 ]]; echo $?; ((y=$x*3)); echo $y
echo ${s:`echo 1+2`*3} ${s:$(echo 1+2)*3} "${s:$x*3}" ${s:"$x"*3} ${s:${x}*3}

#### a dollar part is read before the expression changes the variable
x=3; s='Hello World'; echo "${s: (x++, $x)}" $x
x=3; for ((i=(x++, $x); i<5; i++)); do echo $i; done; echo $x
x=3; [[ x++ -eq $x ]]; echo $? $x; x=3; echo $[ x++, $x ] $x
x=3; for ((; x<$x+1 && x<6; x++)); do echo "x $x"; done

#### plain slices and loops keep working
n=3; s=abcdef; echo ${s:$n} ${s:$n:$((n-1))} ${s: -$n} ${s:${#n}} ${s:n} ${s: -4:n-1} ${s:n>2?1:0}
for ((i=0; i<$n; i++)); do for ((j=$i; j<n; j++)); do echo "$i$j"; done; done
for ((;;)); do break; done; for ((i=0;i<2;)); do ((i++)); done; echo $i

#### a subscript inside a value also takes its dollar parts as text
i=1+2; a=(0 1 2 3 4 5 6 7 8 9); y='a[$i*2]'; echo $((y)) $((a[$i*2])) $((a[i*2])); ((a[$i*2]=99)); echo ${a[*]}
