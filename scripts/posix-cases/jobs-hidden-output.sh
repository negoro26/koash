#### a command substitution waits for programs in its background
x=$(for h in a b c; do { /usr/bin/sleep 0.1; echo host-$h; } & done; wait); echo "$x" | /usr/bin/sort
x=$({ /usr/bin/sleep 0.2; echo late; } & echo now); echo "[$x]"
x=$(/usr/bin/echo prog & wait); echo "[$x]"
f() { for i in 1 2 3; do ( /usr/bin/echo "$i" ) & done; wait; }; x=$(f); echo "$x" | /usr/bin/sort
x=$(eval 'echo e & wait'); echo "[$x]"
x=$( ( { /usr/bin/sleep 0.1; echo deep; } & ) ); echo "[$x]"
x=$({ echo out; echo err >&2; } 2>&1 & wait); echo "$x"
x=$(/usr/bin/seq 20000 & wait); echo "${#x}"
x=$(/usr/bin/sleep 5 > /dev/null 2>&1 & echo quick); echo "[$x]"
printf '%s\n' "$(echo one & wait)" "$(echo two & wait)"

#### process substitution for writing is part of the output
x=$(echo a > >(/usr/bin/cat)); echo "[$x]"
x=$(echo a | /usr/bin/tee >(/usr/bin/tr a b) > /dev/null); echo "[$x]"

#### background output of a builtin before a pipe
eval '{ /usr/bin/sleep 0.1; echo late; } &' | /usr/bin/cat

#### a trap leaves PIPESTATUS alone
trap ':' CHLD; /usr/bin/false | /usr/bin/true; echo "${PIPESTATUS[*]}"; trap - CHLD
trap 'true | true | true' USR1; /usr/bin/false | /usr/bin/sh -c "kill -USR1 $$"; echo "${PIPESTATUS[*]}"

#### the last command keeps its surroundings when it takes over the process
f() { local a=1; X=$a /usr/bin/printenv X; }; ( f ) ; ( f; echo after )
( trap 'echo bye' EXIT; /usr/bin/true ); ( /usr/bin/false ); echo $?; ( ! /usr/bin/false ); echo $?
( /usr/bin/cat <<< here ); ( /usr/bin/cat < <(echo sub) ); ( if /usr/bin/true; then echo then; fi )
( /usr/bin/nosuch ) 2> /dev/null; echo $?; ( cd / && /usr/bin/pwd ); ( x=$(/usr/bin/echo in); echo "$x" )
printf 'echo script "$1"\n' > s; /usr/bin/chmod +x s; ( ./s arg ); g() { /usr/bin/echo g; }; h() { g; echo h; }; ( h )
( /usr/bin/wc -c <<< "$(printf '%0200000d' 1)" ); ( /usr/bin/sh -c 'exit 5' ); echo $?; ( { /usr/bin/echo b; } && echo c )

#### the whole and-or list before & runs in the background
d=$PWD; cd / && /usr/bin/true & wait; [ "$PWD" = "$d" ] && echo same folder
x=1; { x=2; } && x=3 && /usr/bin/true & wait; echo "x=$x"
/usr/bin/false && echo no & wait $!; echo "status $?"
/usr/bin/false || exit 3 & wait $!; echo "status $?"
true && ! true & wait $!; echo "status $?"
{ /usr/bin/sleep 0.3 && echo late; } & echo early; wait
/usr/bin/sleep 0.3 && echo late & echo early; wait
echo a; echo b && echo c > f & wait; /usr/bin/cat f
echo one && echo two & echo three | /usr/bin/cat > g; wait; /usr/bin/cat g
if /usr/bin/true && /usr/bin/true & then echo then; fi; wait
for i in 1 2; do /usr/bin/true && echo "$i" >> h & wait; done; /usr/bin/cat h
/usr/bin/cat <<E && echo after & wait
here $x
E
f() { cd / && /usr/bin/pwd & }; f; wait; declare -f f
x=$(/usr/bin/true && echo in & wait); echo "[$x]"
set -e; /usr/bin/false && echo no & wait $! || echo "failed $?"; echo end

#### exec keeps input that this shell has to feed
( exec /usr/bin/wc -c <<< "$(printf '%0200000d' 1)" ); ( exec /usr/bin/sh -c '/usr/bin/cat; exit 7' <<< fed; echo no ); echo $?
exec 2> /dev/null; ( exec /usr/bin/nosuch <<< x; echo no ); echo $?

#### a last subshell is a real subshell
RANDOM=3; x=$RANDOM; next=$RANDOM; RANDOM=3; x=$RANDOM; ( [ "$RANDOM" = "$next" ] && echo same || echo fresh )

#### the exit trap of a last subshell sees its variables
f() { ( x=5; trap 'echo "x=$x"' EXIT; exit 4 ); }; f
