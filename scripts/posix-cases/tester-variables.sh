#### the platform variables are set, not exported and free to assign and unset
echo "$OSTYPE $OPTERR"
[[ $MACHTYPE == "$HOSTTYPE"-*-linux-gnu ]]; echo $?
[[ $HOSTNAME == "$(uname -n)" ]]; echo $?
[[ $BASH == /* && -x $BASH ]]; echo $?
env | grep -cE '^(HOSTNAME|OSTYPE|HOSTTYPE|MACHTYPE|OPTERR|BASH)='
for name in HOSTNAME OSTYPE HOSTTYPE MACHTYPE OPTERR BASH; do declare -p $name | cut -c1-12; done
OSTYPE=mine; HOSTNAME=here; echo "$OSTYPE $HOSTNAME"
unset OSTYPE MACHTYPE BASH; echo "[$OSTYPE$MACHTYPE$BASH]"; (echo "[$OSTYPE]"); { echo "[$OSTYPE]"; } | cat

#### a platform variable from the environment is kept, OPTERR and BASH are not
env OSTYPE=me HOSTNAME=x HOSTTYPE= OPTERR=0 BASH=foo "$BASH" -c 'echo "$OSTYPE $HOSTNAME [$HOSTTYPE] $OPTERR"; [[ $BASH == foo ]]; echo $?; declare -p OSTYPE OPTERR'

#### the clock variables read the time and ignore assignment
now=$(date +%s); (( EPOCHSECONDS - now < 5 && EPOCHSECONDS >= now )); echo $?
[[ $EPOCHREALTIME =~ ^[0-9]+\.[0-9]{6}$ ]]; echo $?
EPOCHSECONDS=3; echo $? ${#EPOCHSECONDS}; EPOCHREALTIME=3; echo $? ${#EPOCHREALTIME}
[[ -v EPOCHSECONDS ]]; echo $?
unset EPOCHSECONDS; echo "[$EPOCHSECONDS]"; EPOCHSECONDS=3; echo $EPOCHSECONDS

#### BASH_ARGV0 reads and sets the name of the script
[[ $BASH_ARGV0 == "$0" ]]; echo $?
BASH_ARGV0=renamed; echo "$0 $BASH_ARGV0"
(BASH_ARGV0=inner; echo "$0"); echo "$0"
unset BASH_ARGV0; echo "[$BASH_ARGV0] $0"

#### computed variables exist for -v and declare -p
for name in SECONDS UID EUID PPID RANDOM LINENO BASHPID SHELLOPTS; do [[ -v $name ]]; echo "$name $?"; done
declare -p UID RANDOM SECONDS PPID BASHPID EPOCHSECONDS | sed 's/=.*//'
echo "${UID@a} ${RANDOM@a}" ${!UI*} ${!SECO*}

#### readonly takes computed variables and lists them
readonly UID; echo $?
readonly RANDOM; echo $?
readonly -p | sed 's/=.*//'
SECONDS=3; echo $?; export SECONDS=7; env | grep SECONDS

#### unset turns a computed variable into a plain one
unset RANDOM; echo "$? [$RANDOM]"; RANDOM=5; echo $RANDOM; declare -p RANDOM
unset SECONDS; [[ -v SECONDS ]]; echo $?; SECONDS=4; SECONDS+=1; echo $SECONDS
unset UID 2>/dev/null; echo $?
(unset PPID) 2>/dev/null; echo $?

#### a local computed variable is plain and comes back after the call
SECONDS=100
f() { local SECONDS; echo "[$SECONDS]"; SECONDS=9+1; echo $SECONDS; unset SECONDS; echo "[$SECONDS]"; }; f; echo $SECONDS
g() { local UID=3; echo $?; }; g 2>/dev/null
(unset SECONDS; echo "[$SECONDS]"); echo $SECONDS

#### SECONDS takes arithmetic and reaches a subshell
SECONDS=100; echo $SECONDS; SECONDS=5+5; echo $SECONDS; SECONDS=x; echo $SECONDS; SECONDS=100; SECONDS+=3; echo $SECONDS; ((SECONDS += 9)); echo $SECONDS
{ echo $SECONDS; } | cat; (SECONDS=5); echo $SECONDS

#### RANDOM gives the sequence of its seed
RANDOM=42; echo $RANDOM $RANDOM $RANDOM
RANDOM=0; echo $RANDOM $RANDOM; RANDOM=-1; echo $RANDOM; RANDOM=4294967296; echo $RANDOM; RANDOM=abc; echo $RANDOM
RANDOM=2147483647; echo $RANDOM $RANDOM
RANDOM=2+3; echo $RANDOM; ((RANDOM = 5)); echo $((RANDOM)); read RANDOM <<< 42; echo $RANDOM; printf -v RANDOM 42; echo $RANDOM
declare -n die=RANDOM; die=42; echo $die
declare -x RANDOM=5; echo $RANDOM
for RANDOM in 42 5; do echo $RANDOM; done
RANDOM=7; for ((i = 0; i < 2000; i++)); do ((sum += RANDOM)); done; echo $sum

#### a subshell does not disturb the sequence of its parent
RANDOM=5; (echo $RANDOM) >/dev/null; echo $RANDOM
RANDOM=5; x=$(echo $RANDOM); echo $RANDOM; (RANDOM=42; echo $RANDOM); echo $RANDOM
RANDOM=5; a=$(echo $RANDOM $RANDOM $RANDOM); b=$(echo $RANDOM $RANDOM $RANDOM); [[ $a == "$b" ]]; echo $?

#### a second local or declare in a function keeps the value
f() { local x=1; local x; echo $x; local -i n=5; local n; n=2+3; echo $n; local -A y; y[a]=1; local -A y; echo ${y[a]}; g; }
g() { local x; echo "[$x]"; }; f
h() { declare z=5; declare z; echo $z; unset z; local z; echo "[$z]"; }; h

#### a readonly global refuses a local of the same name
readonly r=1; f() { local r=2; echo "$? $r"; }; f 2>/dev/null
g() { local -r q=1; h; }; h() { local q=3; echo $q; }; g

#### BASH_COMMAND is the command that runs, with or without a trap
echo "$BASH_COMMAND"
x=1; echo "[$BASH_COMMAND]"
y=$BASH_COMMAND; echo "$y"
f() { echo "in ${BASH_COMMAND%% *} ${#BASH_COMMAND}"; }; f 1 2
trap 'echo "E:$BASH_COMMAND"' ERR
y=2; echo "$BASH_COMMAND"
y=$(echo "$BASH_COMMAND"); echo "$y"
x=$(false)
y=3; false
trap 'echo "X:$BASH_COMMAND"' EXIT
y=5
