#### printf -v into an indexed array
printf -v 'a[1]' %s x; echo $?; declare -p a
i=2; printf -v 'a[i+1]' %s-%s y z; printf -v "a[$i]" w; printf -v 'a[-1]' last; declare -p a

#### printf -v into an associative array
declare -A m; k='a b'
printf -v 'm[k]' 1; printf -v 'm[x y]' 2; printf -v 'm[$k]' 3; printf -v 'm["q"]' 4; printf -v 'm[a[0]]' 5
for key in k 'x y' 'a b' q 'a[0]'; do echo "$key=${m[$key]}"; done; echo ${#m[@]}

#### printf -v keeps every byte of the text
declare -A m; printf -v 'm[t]' '%s\n' "it's \"\$x\" \`y\` \\ (a b) *" ; printf '%s' "${m[t]}"
printf -v 'a[0]' '\n\t\001 é'; printf '%s' "${a[0]}" | od -An -tx1
printf -v 'a[1]' ''; declare -p a | wc -l; echo "[${a[1]}]"

#### printf -v with a bad place
for t in 'a[]' 'a[1' '1a[1]' 'a[1]x' 'a]' '[1]' 'a[1]=2' 'a+=' ''; do printf -v "$t" x 2>/dev/null; echo $?; done
printf -v 'a[@]' x 2>/dev/null; echo $?; printf -v 'a[-3]' x 2>/dev/null; echo $?
declare -A m; printf -v 'm[]' x 2>/dev/null; echo $?; declare -p a 2>/dev/null; echo $?

#### read into elements
read 'a[1]' b 'a[3]' <<< 'x y z w'; echo $?; declare -p a b
declare -A m; read -r 'm[k]' 'm[j j]' <<< 'x y\z w'; echo "${m[k]}|${m[j j]}"
k=K; read 'm[$k]' <<< v; echo "${m[K]}"

#### read into elements at the end of the input
printf x | { read 'a[1]'; echo $?; declare -p a; }
printf '' | { read 'a[1]' b; echo $?; declare -p a b; }

#### read with a bad place
for t in 'a[' 'a[]' 'a[1]x' '1[1]'; do read "$t" <<< x 2>/dev/null; echo $?; done
read 'a[-5]' <<< x 2>/dev/null; echo $?; read -a 'a[1]' <<< x 2>/dev/null; echo $?

#### an element of a scalar makes an array
s=old; printf -v 's[1]' n; declare -p s; t=old; read 't[2]' <<< n; declare -p t

#### integer and case attributes apply
declare -ai n; printf -v 'n[1]' 2+3; read 'n[2]' <<< 4+4; declare -p n
declare -i z; read z <<< 2+2; echo $z; printf -v z 3+3; echo $z
declare -u u; printf -v u abc; echo $u; declare -au w; read 'w[1]' <<< abc; declare -p w

#### readonly arrays refuse
readonly -a r=(1); printf -v 'r[1]' x 2>/dev/null; echo $?; read 'r[1]' <<< x 2>/dev/null; echo $?; declare -p r

#### elements in functions and subshells
f() { local -a l; printf -v 'l[2]' x; read 'l[3]' <<< y; declare -p l; }
f; declare -p l 2>/dev/null; echo $?
(printf -v 'q[1]' x; declare -p q); declare -p q 2>/dev/null; echo $?

#### elements through a reference
declare -n r=a; printf -v 'r[1]' x; read 'r[2]' <<< y; declare -p a

#### a loop that fills arrays
while read -r 'names[i]' 'ages[i]'; do ((i++)); done <<< $'ann 30\nbob 41'
echo "${names[0]} ${names[1]} ${ages[0]} ${ages[1]}"
