#### read takes its input from a chosen descriptor
printf 'a1\na2\na3\n' > a; printf 'b1\nb2\n' > b; exec 3< a 4< b; while read -r -u 3 x && read -r -u4 y; do echo "$x $y"; done; read -u 3 z; echo "$? [$z]"; exec 3<&- 4<&-; read -r -u 3 l 2>/dev/null; echo "$? [$l]"
while read -r -u 9 l; do read -r in < b; echo "$l $in"; done 9< a; read -u 5 -a w 5<<< 'p q r'; echo "${#w[@]} ${w[2]}"; mapfile -t -u 6 m 6< a; echo "${m[*]}"; read -u x l 2>/dev/null; echo $?

#### read -N takes exactly that many characters
printf 'ab\ncdé f\\g' > f; read -r -N 4 x < f; printf '[%s] %s\n' "$x" $?; { read -r -N 5 a; read -r -N 3 b; read -r -N 9 c; echo "$? [$b] [$c]"; } < f; printf '[%s]\n' "$a"; IFS=c read -r -N 5 p q < f; printf '[%s][%s]\n' "$p" "$q"; read -N 2 e < /dev/null; echo "$? [$e]"

#### a named descriptor gets a free number and stays open
exec {out}> o; echo one >&$out; echo two >&"$out"; [ "$out" -ge 10 ] && echo high; exec {out}>&-; echo gone >&$out; echo $?; cat o; exec {in}< o; read -r -u $in l; echo "$l"; read -r l <&$in; echo "$l"; exec {in}<&-
exec {a}>> o {b}< o; echo three >&$a; cat <&$b; exec {a}>&- {b}<&-; { echo x >&$k; } {k}> p; cat p; echo y >&$k; cat p; f() { local t; exec {t}> q; echo in >&$t; exec {t}>&-; }; f; cat q; exec {dup}>&1; echo to-stdout >&$dup; exec {here}<<< text; cat <&$here
