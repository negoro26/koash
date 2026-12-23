#### tail reads its input from where it stands
seq 5 > f; tail -n 2 < f; { read -r a; read -r b; tail -n 9; } < f; { read -r a; tail -c 4; } < f; tail -n +4 < f; tail -c +8 < f; tail -n 0 < f; { tail -n 1; cat; } < f

#### tail keeps the last part of a long stream
seq 300000 | cat | tail -n 3; seq 300000 | tail -c 9; printf 'a\nb' | tail -n 1; echo; printf '\n\n' | tail -n 1 | wc -c; : | tail -n 2; tail -n 2 < /dev/null; seq 300000 | tail -n 200000 | head -n 1

#### tail of a file without a final newline and of an empty file
printf 'x\r\ny' > f; tail -n 1 < f; echo; tail -n 2 < f | od -c | head -n 2; : > e; tail -n 1 < e; echo $?

#### grep stops at the line count of a following head
seq 300000 > f; cat f | grep -n 9 | head -n 3; grep -n 9 f | head -3; grep 99999 f f | head -n 3; grep -c 9 f | head -n 1; grep zzz f | head -n 2; echo "$?"; grep -n 9 < f | head -n 2; grep -v 1 f | head -n 2; yes | grep -n y | head -n 2

#### grep before head keeps a file without a final newline apart from the next
printf 'one x' > a; printf 'two x\n' > b; grep x a b | head -n 5; grep -h x a b 2>/dev/null | head -n 1; cat a | grep -n x | head -n 5; cat a | tail -c 2

#### mapfile and read take whole lines, odd bytes and the rest of the input
printf 'a\\tb\nc  d\n\ne' > f; mapfile -t m < f; declare -p m; mapfile m < f; echo "${#m[@]}|${m[3]}|"; { mapfile -t -n 2 m; read -r x; read -r y; echo "[$x][$y]"; } < f; echo "${m[@]}"
printf 'a\0b\nc' > z; mapfile -t m < z; echo "${m[@]}"; while read a b; do echo "[$a][$b]"; done < f; while IFS= read -r l || [ -n "$l" ]; do echo "[$l]"; done < f; mapfile -d c -t m < f; echo "${#m[@]}"; printf 'x\\\ny\n' > c; read v < c; echo "$v"

#### an inverted grep stops as soon as it knows enough
yes | grep -qv n; echo $?; yes | grep -v n | head -n 2; yes | grep -nv n | head -n 1; seq 300000 > f; grep -v 1 f | head -n 2; grep -nv 1 f f | head -n 3; cat f f | grep -v 1 | head -n 2; grep -lv 1 f; cat f f | grep -cv 1

#### grep into /dev/null only decides the status
seq 300000 | grep 1 > /dev/null; echo "${PIPESTATUS[*]}"; seq 300000 | grep -q 1; echo $?; printf 'a\nb\n' > f; grep b f > /dev/null; echo $?; grep z f > /dev/null; echo $?; grep -c z f > /dev/null; echo $?; grep a f nope > /dev/null 2>&1; echo $?; grep a nope f > /dev/null 2>&1; echo $?; grep z nope f > /dev/null 2>&1; echo $?; if grep -v a f > /dev/null; then echo yes; fi; { grep b f; echo x; } > /dev/null; echo $?; grep b f > /dev/null | cat; echo "${PIPESTATUS[*]}"; grep b f 2> /dev/null
