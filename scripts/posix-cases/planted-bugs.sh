#### a continue that counts outer loops leaves the inner one after a failed test
for i in 1 2; do for j in 1 2; do false || continue 2; echo "no $i$j"; done; echo "no $i"; done; echo end
for i in 1 2; do for k in 1 2; do for j in 1 2; do [ $j = 2 ] || continue 2; echo no; done; echo no; done; echo "k $i"; done
i=0; while [ $i -lt 2 ]; do i=$((i+1)); for j in a b; do for k in c d; do continue 2; done; echo no; done; echo "i $i"; done

#### loop words with leading zeros are octal in arithmetic
s=0; for i in 010 7 -3; do ((s+=i)); done; echo $s
s=0; for i in 010 011; do s=$((s+i)); done; echo $s
i=010; ((i++)); echo $i

#### quotes on a here-document line keep the operator inside a word
cat <<A; echo 'x
y'; echo done
body
A
cat <<A && echo "a
b" && echo 'c
d'
two
A

#### a backslash before a closing brace or parenthesis stays in the word
x=abc; echo "${x:-\}}" "${y:-a\}b}" "$(echo \))" "$(echo a\)b)"
echo ${y:-a\}b}; echo $(( $(echo 1\+1) ))
case x in x) echo $(echo \) \() ;; esac

#### a backslash in double quotes escapes only the special characters
echo "\}" "\/" "a\}b" "\$x" "\\" "\a" "\'"

#### indirect expansion against the count and last job forms
set -- p q r; n=2; m=n
echo "${!n}" "${!m}" "${!#}" "${#}" "${#n}"
echo "${!}" "[${!:-none}]"

#### a shift right inside a loop keeps the sign
x=-8; for ((i = 0; i < 3; i++)); do ((x >>= 1)); y=$((x >> 1)); done; echo $x $y
