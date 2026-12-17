#### dynamic RANDOM stays in range and varies
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do r=$RANDOM; [ "$r" -ge 0 ] && [ "$r" -le 32767 ] || echo "bad $r"; done
a=$RANDOM; b=$RANDOM; c=$RANDOM; d=$RANDOM
[ "$a $b $c" = "$a $a $a" ] && [ "$d" = "$a" ] && echo constant || echo varies

#### dynamic RANDOM reseeded reproduces its sequence
RANDOM=42; a="$RANDOM $RANDOM $RANDOM"
RANDOM=42; b="$RANDOM $RANDOM $RANDOM"
[ "$a" = "$b" ] && echo same || echo different
RANDOM=43; c="$RANDOM $RANDOM $RANDOM"
[ "$a" = "$c" ] && echo same || echo different

#### dynamic RANDOM works in arithmetic and expansions
x=$((RANDOM % 10)); [ "$x" -ge 0 ] && [ "$x" -lt 10 ] && echo modulo
(( RANDOM >= 0 && RANDOM < 32768 )) && echo compare
echo ${RANDOM:+set}
[ "${#RANDOM}" -ge 1 ] && [ "${#RANDOM}" -le 5 ] && echo length

#### dynamic SECONDS counts from an assignable offset
[ "$SECONDS" -ge 0 ] && echo started
SECONDS=100
[ "$SECONDS" -ge 100 ] && [ "$SECONDS" -lt 110 ] && echo offset
(( SECONDS >= 100 )) && echo arith

#### dynamic LINENO names the line of the running command
echo $LINENO
echo a; echo $LINENO

f() {
  echo in-f $LINENO
}
f
if true; then
  echo in-if $LINENO
fi
x=$LINENO; echo $x
echo "$(echo $LINENO)"
echo $((LINENO + 1))
for i in 1 2; do
  echo loop $LINENO
done
f

#### dynamic process ids match the system
read -r _ _ _ parent _ < /proc/$$/stat
[ "$PPID" = "$parent" ] && echo ppid
[ "$UID" = "$(/usr/bin/id -u)" ] && echo uid
[ "$EUID" = "$(/usr/bin/id -u)" ] && echo euid
[ "$BASHPID" = "$$" ] && echo bashpid

#### dynamic UID is readonly
(UID=5) 2>/dev/null; echo $?
(PPID=5) 2>/dev/null; echo $?
