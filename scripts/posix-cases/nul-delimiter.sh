#### an empty delimiter means the NUL byte
printf 'a\0b c\0d' > z; mapfile -d '' m < z; echo "${#m[@]}|${m[0]}|${m[1]}|${m[2]}"; mapfile -t -d '' m < z; echo "${#m[@]}|${m[1]}"
while IFS= read -r -d '' x; do echo "[$x]"; done < z; read -d '' a b < z; echo "$? $a $b"; while IFS= read -r -d '' x || [ -n "$x" ]; do echo "($x)"; done < z

#### names from find -print0 arrive one by one
mkdir d; : > 'd/a b'; : > d/c; : > $'d/n\nl'; find d -type f -print0 | sort -z | while IFS= read -r -d '' f; do echo "<$f>"; done
while IFS= read -r -d '' f; do echo "<$f>"; done < <(find d -type f -print0 | sort -z); mapfile -d '' -t l < <(find d -type f -print0); echo ${#l[@]}

#### a NUL byte inside a line
printf 'p q\0r\nz\n' > y; read v < y; echo "[$v]"; mapfile -t m < y; echo "[${m[0]}][${m[1]}]"

#### read with an empty delimiter keeps the final newline of the file
printf 'a\nb\n' > f; IFS= read -r -d '' v < f; echo "$? ${#v}"; read -r -d '' v < f; echo "$? ${#v}"; read -d '' -a arr < f; echo "${#arr[@]} ${arr[1]}"

#### mapfile keeps line endings unless told to trim them
printf 'a\nb\n\nc' > f; mapfile m < f; printf '%q ' "${m[@]}"; echo; mapfile -t m < f; printf '%q ' "${m[@]}"; echo; mapfile -s 1 -n 2 m < f; printf '%q ' "${m[@]}"; echo
{ mapfile -n 1 m; cat; } < f; seq 3 | { mapfile -t -n 1 m; cat; }; mapfile -d b m < f; printf '%q ' "${m[@]}"; echo; seq 50000 | { mapfile -t m; echo "${#m[@]} ${m[49999]}"; }
