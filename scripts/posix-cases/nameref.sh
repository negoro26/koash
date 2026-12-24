#### a nameref reads and writes the variable it names
x=1; declare -n r=x; echo "$r ${#r} ${r:-no}"; r=2; echo $x; ((r+=5)); echo "$x $((r*2))"; r+=9; echo $x; unset r; echo "[${x-gone}]"; declare -n s=y; s=new; echo "$y"; printf -v s %03d 7; echo "$y"; read -r s <<< line; echo "$y"; for s in y; do echo "$s"; done; unset -n s; echo "[${s-gone}][$y]"

#### a nameref to an array works like the array
a=(p q r); declare -n v=a; echo "${v[1]} ${#v[@]} ${v[-1]} ${v[*]:1} ${!v[*]}"; v+=(s); v[0]=P; echo "${a[*]}"; unset 'v[1]'; echo "${!a[@]}"; for e in "${v[@]}"; do printf '<%s>' "$e"; done; echo; v=(n m); echo "${a[*]}"; mapfile -t v <<< $'l1\nl2'; echo "${a[1]}"; declare -A m=([k]=1); declare -n w=m; w[j]=2; echo "${w[k]}${m[j]} ${#w[@]}"

#### functions return through namerefs
split() { local -n out=$1; local IFS=$2; read -ra out <<< "$3"; }; split parts , a,b,c; echo "${#parts[@]} ${parts[2]}"; add() { local -n l=$1; shift; l+=("$@"); }; add list 1 2; add list '3 4'; echo "${#list[@]} ${list[2]}"; swap() { local -n p=$1 q=$2; local t=$p; p=$q; q=$t; }; c=1 d=2; swap c d; echo "$c $d"
put() { local -n _m=$1; _m[$2]=$3; }; declare -A conf; put conf host h1; put conf port 80; echo "${conf[host]}:${conf[port]}"; outer() { local z=in; inner z; echo $z; }; inner() { local -n i=$1; i=changed; }; outer; echo "[${z-unset}]"

#### the reference itself can be seen and changed
declare -n r=x; x=5; echo "${!r}"; declare -p r; y=6; declare -n r=y; echo "$r"; [[ -v r ]] && echo set; declare -n e; e=x; echo "$e"; [[ -R r ]] && echo ref; [[ -R x ]] || echo plain; declare +n r; echo "$r"; export -n x

#### transforms of the name a nameref holds
declare -rx rx=v; declare -n r=rx; echo "${!r@A}|${!r@a}|${!r@Q}|${!r@U}"
declare -n r2=r; echo "${!r2}" "${!r2@A}"
declare -i n; declare -n rn=n; echo "[${!rn@A}][${!rn@a}]"; declare -n un=nosuch; echo "[${!un@A}][${!un@a}]"
f() { local -n q=$1; echo "${!q} ${!q@A} ${q@A}"; }; x=5; f x
