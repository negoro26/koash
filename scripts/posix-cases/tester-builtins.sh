#### readonly with an array value applies to the finished array
declare -ar a=(1 2); echo "${#a[@]}"; declare -p a
declare -ra b=(1 2); declare -Ar m=([k]=v); declare -r c=(1 2 3) d=(4) e=5; declare -p b m c d e
f() { local -ar l=(6 7); local -r n=(8); declare -p l n; }; f
readonly -a g=(1 2); readonly h=(3); readonly -A i=([x]=y); declare -p g h i
declare -air j=(1+1 2); declare -aur k=(ab c); typeset -arx o=(p "q r"); declare -p j k o
declare -a z=(1); declare -r z+=(2); declare -p z
declare -r s=($(echo 1 2)); declare -p s

#### an array assignment to a readonly array fails and drops the line
declare -ar a=(1)
declare -a a=(2) 2>/dev/null; echo same line
echo "$?"; declare -p a
readonly a=(3) 2>/dev/null; echo same line
echo "$?"; declare -p a
a+=(4) 2>/dev/null; echo same line
declare -p a
if declare a=(2) 2>/dev/null; then echo yes; else echo no; fi
echo end

#### a declared array without a value is not an empty array
declare -a a; declare -A b; declare -a c=(); declare -A d=()
declare -p a b c d
declare | grep -c '^[ab]='
[[ -v b ]] || echo unset
f() { local -a l; declare -p l; l=(); declare -p l; }; f
(declare -p a b)
a[1]=x; b+=([k]=v); declare -p a b
declare -a e; mapfile -t e < /dev/null; declare -p e

#### set -u and the length of an array that was never assigned
set -u
declare -A m; declare -a a; declare s; x=1
(echo "${#m[@]}") 2>/dev/null; echo "$?"
(echo "${#a[*]}") 2>/dev/null; echo "$?"
(echo "${#s[@]}") 2>/dev/null; echo "$?"
(echo "${#nope[@]}") 2>/dev/null; echo "$?"
(echo "${#x[@]}") 2>/dev/null; echo "$?"
(((${#m[@]} == 0))) 2>/dev/null; echo "$?"
f() { local -a l; echo "${#l[@]}"; echo in; }; (f) 2>/dev/null; echo "$?"
m=(); a=(); echo "${#m[@]} ${#a[@]}"
b=(1); unset 'b[0]'; echo "${#b[@]}"
echo "${#a[@]}${#q[@]}" 2>/dev/null; echo same line
echo end

#### cp -r of a path that ends in a dot copies the contents
mkdir -p src/sub d1 d2 d3 d4 d5 e/q; echo a > src/a; echo b > src/sub/b
cp -r src/. d1; cp -a src/./ d2; cp -r src/sub/.. d3; cp -r src/sub/./. d4
(cd src && cp -r . ../d5 && cp -r ./ ../d5)
cp -r src/. new; cp -r src/. src/sub/. e; cp -r src/ e
find d1 d2 d3 d4 d5 new e | sort
cp -rv src/. d1/sub | sort

#### mv refuses a source that ends in a dot
mkdir -p src/sub g; echo a > src/a
mv src/. g 2>/dev/null; echo $?
mv src/. h 2>/dev/null; echo $?
mv src/sub/.. g 2>/dev/null; echo $?
find . -mindepth 1 -name '[a-z]*' -not -name '*.sh' | grep -v '^./script' | sort

#### |& sends the standard error of a compound command
{ echo o; echo e >&2; } |& sed 's/^/1/'
( echo o; echo e >&2 ) |& sed 's/^/2/'
for i in 1 2; do echo "$i" >&2; done |& sed 's/^/3/'
for ((i = 0; i < 2; i++)); do echo "$i" >&2; done |& sed 's/^/4/'
while true; do echo e >&2; break; done |& sed 's/^/5/'
if true; then echo e >&2; fi |& sed 's/^/6/'
case a in a) echo e >&2 ;; esac |& sed 's/^/7/'
echo in | { cat; echo e >&2; } |& sed 's/^/8/'
{ { echo x >&2; } |& cat; } | sed 's/^/9/'
{ echo k >&2; } |& { sed 's/^/10/'; echo l >&2; } |& sed 's/^/11/'
v=$({ echo k >&2; } |& sed 's/^/12/'); echo "$v"
g() { { echo x >&2; } |& sed 's/^/13/'; }; g

#### |& goes after the redirections the command already has
{ echo o; echo e >&2; } > f |& sed 's/^/1/'; cat f
{ echo o; echo e >&2; } 2> f |& sed 's/^/2/'; cat f
{ cat; echo e >&2; } << E |& sed 's/^/3/'
body
E
{ cat <<E; echo e >&2; } |& sed 's/^/4/'
body
E

#### two here-documents on a piped compound command
{ cat; cat <&3; } << A 3<< B | sed 's/^/1/'
a
A
b
B

#### a digit outside the base is an error when it is reached
echo start
echo "$((08))" 2>/dev/null; echo same line
echo "$?"
((08)) 2>/dev/null; echo "$?"
echo $((1 + 09)) 2>/dev/null
echo "$?"
echo $((2#3)) 2>/dev/null
echo $((65#1)) 2>/dev/null
echo $((12ab)) 2>/dev/null
echo $((0 && 08)) 2>/dev/null
echo "$?"
for ((i = 08; i < 1; i++)); do echo x; done 2>/dev/null; echo "$?"
if false; then echo $((08)); fi; echo "$?"
f() { echo $((08)); echo in; }
f 2>/dev/null
echo "$?"
(echo $((08)); echo in) 2>/dev/null; echo "$?"
v=$(echo $((08)); echo in) 2>/dev/null; echo "$? [$v]"
a=(1 2); echo ${a[08]} 2>/dev/null
echo ${v:08} 2>/dev/null
echo $((y = 5, 08)) 2>/dev/null
echo "$y"
if ((09)) 2>/dev/null; then echo yes; else echo no; fi
echo $((010 + 0x1F + 2#101 + 64#_))

#### mapfile -O keeps the other elements
printf 'a\nb\nc\nd\n' > in
out=(x y z w v u q); mapfile -O 2 -t out < in; declare -p out
mapfile -t -O2 -n 2 -s 1 new < in; declare -p new
readarray -tO 0 out < in; declare -p out
s=text; mapfile -tO 1 s < in; declare -p s
mapfile -O -1 q < in 2>/dev/null; echo $?
mapfile -O x q < in 2>/dev/null; echo $?

#### mapfile -C runs its callback before it stores the record
printf 'a\nb\n c\nd\ne\n' > in
cb() { echo "[$1][$2] ${#m[@]}"; }
mapfile -t -C cb -c 2 m < in; declare -p m
mapfile -C cb -c 1 -n 2 m < in; declare -p m
mapfile -t -C cb -c 2 -O 3 -s 1 m < in; declare -p m
mapfile -t -C cb m < in; echo $?
mapfile -c 2 -t m < in; echo "${#m[@]}"
mapfile -c 0 m < in 2>/dev/null; echo $?
mapfile -c x m < in 2>/dev/null; echo $?
printf '1\n2\n3\n4\n5\n' | { mapfile -t -C 'read x; echo got $x; :' -c 1 m; declare -p m; }
mapfile -t -C 'exit 7;' -c 2 m < in
echo unreached

#### kill takes every job spec
sleep 20 & kill %%; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & kill %+; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & kill %; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & kill %sleep; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & kill -s KILL '%?eep 2'; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & a=$!; sleep 21 & kill %-; echo $?; wait $a 2>/dev/null; echo $?; kill %+; wait $! 2>/dev/null; echo $?
sleep 20 & sleep 20 & kill %sleep 2>/dev/null; echo $?; kill %% %-; wait
kill %% 2>/dev/null; echo $?
kill %nope 2>/dev/null; echo $?

#### kill takes -- and process groups
sleep 20 & kill -- $!; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & kill -s TERM -- $!; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & kill -9 -- $!; echo $?; wait $! 2>/dev/null; echo $?
kill -0 -- $$; echo $?
kill -TERM -- -99999999 2>/dev/null; echo $?
kill -KILL -99999999 2>/dev/null; echo $?

#### kill reports a bad operand and goes on with the next
sleep 20 & kill nope $! 2>/dev/null; echo $?; wait $! 2>/dev/null; echo $?
sleep 20 & kill -- 99999999 %+ '' 2>/dev/null; echo $?; wait $! 2>/dev/null; echo $?
kill nope 2>/dev/null; echo $?
kill '' 2>/dev/null; echo $?
sleep 20 & kill --signal=9 $! 2>/dev/null; echo $?; kill -0 $!; echo $?; kill $!
kill -l 137; kill -l 9 15; kill -l nope 2>/dev/null; echo $?

#### cat refuses to copy a file into itself
exec 5>&1
(exec > o; echo data; cat o; echo $? >&5) 2>/dev/null; cat o
(echo x > p; cat p >> p; echo $? >&5) 2>/dev/null; cat p
echo y > q; echo z > r; cat q r >> q 2>/dev/null; echo $?; cat q
cat < q >> q 2>/dev/null; echo $?; cat - < q >> q 2>/dev/null; echo $?; cat q
ln r s; ln -s r t; cat s >> r 2>/dev/null; echo $?; cat t >> r 2>/dev/null; echo $?; cat r
cat r | cat - r >> r 2>/dev/null; echo $?; cat r

#### cat may read and write one file when nothing is left to read
echo x > p; cat p > p; echo $?; cat p
: > e; cat e >> e; echo $?
echo y > q; cat q | cat >> q; echo $?; cat q
echo z > r; cat r r > s; cat s; cat r /dev/null > /dev/null; echo $?

#### rm -r through a symlink with a trailing slash empties the directory
t() { mkdir r r/s; echo 1 > r/f; ln -s r l; ln -s nope g; echo f > f; "$@" 2>/dev/null; echo "$? $(echo * r/*)"; rm -rf r l g f; }
t rm -rf l/
t rm -r l/
t rm l/
t rm -f l/
t rm -rf l//
t rm -rf ./l/
t rm -rf l/ r
t rm -rf g/
t rm -r g/
t rm -rf f/
t rm -r f/
t rm -f f/
t rm -rf l/s/
t rm -rf l
t rmdir l/

#### pushd and popd print the stack on one line
HOME=$PWD; mkdir -p a b 'c d' ax
pushd a; pushd ../b; pushd '../c d'; pushd; popd; dirs; popd; popd
popd 2>/dev/null; echo $?
pushd a | cat
v=$(pushd b); echo "$v"
HOME=$PWD/a; cd ax; dirs | sed 's,^/.*/,/,'
HOME=/; cd /; dirs; pushd /usr; unset HOME; dirs

#### an unknown transformation of a set variable ends the script
w=a
(echo ${w@Z}; echo in) 2>/dev/null; echo "$?"
v=$(echo ${w@Z}; echo in) 2>/dev/null; echo "$?"
echo ${nope@Z}; echo "$?"
f() { echo ${w@Z}; echo in; }; (f; echo out) 2>/dev/null; echo "$?"
{ echo ${w@Z}; echo in; } 2>/dev/null | cat; echo "$?"
(for i in ${w@Z}; do echo i; done; echo out) 2>/dev/null; echo "$?"
(x=${w@Z}; echo out) 2>/dev/null; echo "$?"
(eval 'echo ${w@Z}'; echo out) 2>/dev/null; echo "$?"
(echo a > ${w@Z}; echo out) 2>/dev/null; echo "$?"
if false; then echo ${w@Z}; fi
trap 'echo bye $?' EXIT
echo ${w@Z} 2>/dev/null
echo unreached

#### under -c an unknown transformation and :? exit 127, in a subshell 1
s=$(readlink /proc/$$/exe); t() { "$s" -c "$1" 2>/dev/null; echo "$?"; }
t 'w=a; echo ${w@Z}; echo x'
t 'echo ${w:?gone}; echo x'
t 'set -e; w=a; echo ${w@Z}'
t 'w=a; (echo ${w@Z}); echo $?; x=$(echo ${w@Z}); echo $?'
t 'w=a; echo | { echo ${w@Z}; }; echo $?; echo | echo ${w@Z}; echo $?'
t 'set -u; (echo $w); echo $?; echo | echo $w; echo $?; { echo $w; } & wait $!; echo $?'

#### an indirect expansion of an unset name drops the line
echo ${!nope} 2>/dev/null; echo same line
echo "$?"
echo ${!nope-default} 2>/dev/null; echo same line
declare d; echo "[${!d}] [${!1}]"
echo end
