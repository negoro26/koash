#### options end at the first name
mapfile -t a -u 3 <<< x; echo $?; declare -p a
read -r x -p y <<< "q w"; echo "$? $x"
declare b=1 -x; echo $?; declare -p b
export c=1 -n; echo $?; export c -p; echo $?; readonly d=1 -p; echo $?; declare -p c d
f() { local e=1 -r; echo $?; e=2; echo $e; }; f
g=1; unset g -v; echo "$? [$g]"
alias q1=1 -p; echo $?; unalias q1 -a; echo $?
type -t cd -a; echo $?; hash ls -r; echo $?; command -v cd -v; echo $?
umask 022 -S; echo $?; cd / -P; echo $?; pwd x -P >/dev/null; echo $?
wait %9 -n; echo $?; getopts -- a o; echo $?

#### unset reads grouped flags and refuses unknown ones
v=1; f() { :; }; unset -Z v; echo "$? $v"; unset -fv v; echo "$? $v"; unset -v -- v; echo "$? [$v]"; unset -f f; type f; echo $?

#### unset without -v ignores what cannot be a variable
unset "a b"; echo $?; unset 1x; echo $?; unset 'a=b'; echo $?; unset ''; echo $?; unset 'a-b[1]'; echo $?; unset -f 1x; echo $?
unset -v 1x; echo $?; unset -v "a b"; echo $?; unset -v ''; echo $?
foo-bar() { :; }; unset foo-bar; type foo-bar; echo $?

#### trap refuses an unknown option
trap -Z ERR 2>/dev/null; echo $?; false; trap -pZ; echo $?; trap -p
trap 'echo x' USR1; trap -P USR1; trap -P; echo $?; trap -p USR1; trap -- -p USR1; trap -p USR1; trap -p EXIT -p; echo $?

#### command refuses an unknown option
command -Z ls; echo $?; command -p -Z ls; echo $?; command -vZ ls; echo $?; command -- echo -v; command -p echo hi -v
command -pv cd; command -p -v cd; command -v nosuch; echo $?; command -v cd nosuch; echo $?

#### printf -v needs a name
printf -v; echo $?; printf -v x; echo $?; printf -v x a; echo "$x"; printf -- -v; echo

#### cd refuses an empty name
mkdir w; cd w
cd ""; echo $?; cd -- ''; echo $?; cd -P ''; echo $?; CDPATH=/tmp cd ''; echo $?; [[ $PWD == */w ]]; echo $?
HOME=; cd; echo $?; [[ $PWD == */w ]]; echo $?; unset HOME; cd; echo $?; unset OLDPWD; cd -; echo $?

#### declare -A keeps the old text under key 0
a=1; declare -A a; echo $?; declare -p a; k=; declare -A k; declare -p k
b=1; declare -A b=([x]=2); declare -p b; i=1; declare -A i[x]=5; declare -p i; declare -A a=2; declare -p a
g=(); declare -A g; echo $?; declare -A e=(); declare -a e; echo $?
readonly z=1; declare -A z; echo $?; declare -a z; echo $?

#### a reference to its own name reaches the outer variable
f() { local -n a=$1; echo $?; a=7; }; a=1; f a; echo $a
g() { local -n list=$1; list+=(9); echo ${#list[@]}; }; list=(1 2); g list; echo ${list[@]}
declare -n rr=rr; echo $?

#### find -type takes every kind and lists
mkdir d; mkfifo d/p; ln -s p d/l; touch d/f
for t in p s b c f,l p,d d,d f,x; do echo "== $t"; find d -type $t | sort; done; find d -type x; echo $?; find /dev/null -type c

#### cp --preserve and --no-preserve take a list
umask 077; echo x > f; chmod 640 f; touch -d '2020-01-02 03:04:05' f; ln f f2; mkdir o
for a in --preserve --preserve=mode --preserve=timestamps --preserve=mode,timestamps --preserve=all --preserve=ownership --preserve=bogus '-p --no-preserve=mode' --no-preserve=mode; do
  echo "== $a"; cp $a f g; echo $?; stat -c %a g; [[ g -nt f ]]; echo $?; rm -f g
done
cp --preserve=links f f2 o; stat -c %h o/f

#### the last of -q and -v wins in head and tail
printf 'a\nb\n' > f
for a in -vq -qv '-v -q' '-q -v' -vqv; do for c in head tail; do echo "== $c $a"; $c $a -n1 f; $c $a -n1 f f; done; done
