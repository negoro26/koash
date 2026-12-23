#### a slice of an array with gaps goes by index
a=([5]=x [10]=y [11]=z); echo "${a[@]:5:1}|${a[@]:6:1}|${a[@]:0:2}|${a[@]: -1}|${a[@]: -2:1}|${a[*]:10}|${a[@]:12}|${a[@]:0:0}"

#### a slice that starts before the array is empty
b=(1 2 3); echo "${b[@]: -5}|${b[@]: -3}|${b[@]:1}|${b[@]:3}"; set -- p q r; echo "${@: -5}|"; set -- "${@: -4:2}"; echo "$# $2"

#### a slice of the arguments counts the shell name as zero
f() { echo "${@:1:1}|${@: -1}|${@: -3:2}|${*:2}|${@:4}|${@:0:0}"; set -- "${@:0}"; echo $#; }; f p q r

#### a slice of a plain variable is a substring
v=str; echo "${v[@]:0:1}|${v[@]:1}|${#v[@]}"; r='v[@]'; echo "${!r:1:1}"; a=(x y z); r='a[@]'; echo "${!r:1:1}"

#### a negative length of an array slice is an error
b=(1 2 3); (echo "${b[@]:0:-1}") 2>/dev/null; echo $?

#### an array grows by every kind of element
c=q; c+=(r s); declare -p c; d=(1); d+=([4]=x y); declare -p d; declare -i e=(1); e+=(2+3); declare -p e; f=(); f+=(${#f[@]} ${#f[@]}); declare -p f
g=(1 2); g+=(); declare -p g; h+=(a); declare -p h; i=(1 2); i=("${i[@]}" 3); declare -p i; declare -A m=([k]=v); m+=([j]=w); echo ${#m[@]}; declare -u n=(a); n+=(b); echo "${n[@]}"
u() { local w=(1); w+=(2 "${w[@]}"); echo "${w[@]}"; }; u; (i+=(4); echo "${i[@]}"); echo "${i[@]}"

#### counting elements respects set -u
declare -a e; echo "${#e[@]}"; unset zz; echo "${#zz[@]}|${zz[@]:0:1}|"; (set -u; echo "${#zz[@]}") 2>/dev/null; echo $?

#### shift keeps the remaining arguments
set -- a b c d e; while (($#)); do echo "$# $1 $*"; shift; done; set -- 1 2 3; shift 2; echo "$@"; shift 2; echo $? "$@"; f() { shift; echo "$@"; }; f x y z; echo "$@"

#### adding, counting, slicing and shifting stay fast on long lists
a=(); for ((i=0;i<100000;i++)); do a+=($i); x=${#a[@]}; done; for ((i=0;i<100;i++)); do y=${a[@]:i*1000:1}; done; echo $x $y; set -- "${a[@]}"; while (($#)); do shift; done; echo $#
