#### set -a exports what is assigned while it is on
before=0
set -a
x=1; y=2
set +a
z=3
env | grep -E '^(before|x|y|z)=' | sort
declare -p before x y z

#### set -a around a sourced file of settings
printf 'APP_HOST=localhost\nAPP_PORT="80 80"\n# comment\nAPP_URL=$APP_HOST/x\n' > settings.env
set -a; . ./settings.env; set +a
env | grep '^APP_' | sort
after=1; env | grep -c '^after='

#### set -o allexport and its listings
set -o allexport; echo "$-" | grep -c a; set -o | grep allexport | tr -s ' \t' ' '; set +o | grep allexport; echo "$SHELLOPTS" | grep -c allexport
x=1; set +o allexport; y=1; set -o | grep allexport | tr -s ' \t' ' '; declare -p x y

#### set -a reaches read, for, printf -v, getopts, arithmetic, ${v:=w}, select and +=
old=a
set -a
read r <<< 1; for i in a b; do :; done; printf -v p 1; : ${q:=1}; ((z = 4)); let w=5
getopts a o -a; old+=b; readonly ro=1; declare d=1; declare e; declare -i n=4; declare -u U=x
declare -p r i p q z w o old ro d e n U

#### set -a leaves arrays without the attribute until a plain assignment
set -a
arr=(1 2); declare -A as=([a]=b); mapfile mf <<< x; read -a ra <<< '1 2'; el[1]=2
declare -p arr as mf ra el
arr=5; declare -p arr

#### set -a and local variables
set -a
f() { local l=1; local m; declare k=1; env | grep -E '^[lkm]=' | sort; declare -p l m k; }
f; declare -p l 2>/dev/null; echo $?

#### set -a in a subshell ends with it
(set -a; y=2; env | grep '^y='; set +a; z=1; env | grep -c '^z=')
w=1; env | grep -c '^w='; echo "$-" | grep -c a
set -a; (v=1; env | grep '^v='); (set +a); u=1; env | grep '^u='

#### set -a set in a function stays on after it
on() { set -a; }; off() { set +a; }
on; x=1; off; y=1; declare -p x y

#### a variable exported by set -a stays exported, and export -n removes it
set -a; x=1; set +a; x=2; env | grep '^x='
set -a; export -n x; declare -p x; x=3; declare -p x; unset x; x=4; declare -p x

#### set -a through a reference exports the target
set -a; declare -n r=t; r=1; declare -p t

#### set -a does not export variables set for one command, or $_
set -a; x=5 true; declare -p x 2>/dev/null; echo $?; env | grep -c '^x='

#### set -a exports functions defined while it is on
set -a; f() { echo from f; }; set +a; g() { echo no; }
declare -F; bash -c f

#### set -a as a flag of the shell
/proc/$$/exe -a -c 'x=1; env | grep "^x="; echo "$-" | grep -c a'

#### shopt -o allexport
shopt -so allexport; x=1; shopt -uo allexport; y=1; declare -p x y
