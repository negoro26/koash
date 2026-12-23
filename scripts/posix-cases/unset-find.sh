#### unset clears a whole array, takes expressions, and falls back to functions
a=(a b c d e); i=1; unset 'a[i]' 'a[i+2]' 'a[-1]'; echo "${!a[@]}|${a[*]}"; unset 'a[*]'; echo "$? ${#a[@]}"; a+=(x y); echo "${a[*]}"; unset 'a[@]'; echo "$? ${#a[@]}"; a[3]=z; echo "${!a[@]}"
declare -A m=([k]=1 [j]=2 [i]=3); k=j; unset "m[$k]" 'm[k]'; echo "${!m[@]}"; f() { :; }; unset f; type -t f; echo $?; f() { :; }; f=1; unset f; type -t f; echo "[${f-gone}]"; unset -f f; type -t f; echo $?
g=1; unset -v g; echo "[${g-gone}]"; unset nothing; echo $?; x=1 y=2; unset x y; echo "[$x$y]"; b=(1 2); unset 'b[5]'; echo $?; s=1; unset 's[0]'; echo "[${s-gone}]"

#### find with operators and repeated tests
mkdir -p d/sub; : > d/a.txt; : > d/b.log; : > d/sub/ab.txt; ln -s a.txt d/link
find d ! -type l | sort; echo; find d -type f ! -name '*.log' | sort; echo; find d \( -name '*.log' -o -type l \) | sort; echo; find d -name 'a*' -name '*b.txt'; find d -type f,l | sort; echo; find d -not -type d | sort; echo; find d -type f -name '*.txt' | sort; find d -maxdepth 1 -type d
