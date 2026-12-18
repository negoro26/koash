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

#### brace-char-range-across-punctuation-keeps-every-step
echo {z..Z..5}
echo {a..Z}
echo {Z..a}
echo {Z..a..2}
echo {a..Z..3}
echo {A..z..7}
echo {z..A..-4}
echo {A..a}
echo {a..A..2}

#### brace-char-range-backslash-is-an-escape-in-the-word
echo pre{z..Z..5}-s
echo a{Z..a..2}
printf '<%s>' {Z..a}; echo
printf '<%s>' {Z..a..5}x; echo
r=(pre{z..Z..5}-s {Z..a..2}); echo "${#r[@]} ${r[*]}"

#### brace-char-range-needs-letters-at-both-ends
echo {[..a} {!..~} {a..*} {_..a} {a.._} {1..a} {a..1} {a..\;}
