#### if-then-else-true-branch
if true; then
  echo yes
else
  echo no
fi

#### if-elif-else-numeric-chain
n=2
if [ "$n" -eq 1 ]; then
  echo one
elif [ "$n" -eq 2 ]; then
  echo two
elif [ "$n" -eq 3 ]; then
  echo three
else
  echo many
fi

#### if-bash-string-compare
s=hello
if [[ $s == hello ]]; then
  echo match
elif [[ $s == world ]]; then
  echo world
else
  echo other
fi

#### if-bash-arithmetic-compare
x=7
if [[ $x -gt 5 && $x -lt 10 ]]; then
  echo in-range
else
  echo out-of-range
fi

#### if-function-condition
check() {
  return 0
}
if check; then
  echo ok
else
  echo failed
fi

#### while-counter
i=0
while [ "$i" -lt 3 ]; do
  echo "count $i"
  i=$((i + 1))
done

#### while-read-heredoc
while IFS= read -r line; do
  echo "line: $line"
done <<EOF
alpha
beta
gamma
EOF

#### while-true-break
n=5
while true; do
  n=$((n - 1))
  if [ "$n" -eq 0 ]; then
    break
  fi
done
echo "done $n"

#### while-false-never-runs
while false; do
  echo never
done
echo after

#### while-read-file-sum
cat > nums.txt <<EOF
1
2
3
4
EOF
total=0
while IFS= read -r n; do
  total=$((total + n))
done < nums.txt
echo "total $total"

#### until-counter
i=0
until [ "$i" -ge 3 ]; do
  echo "u $i"
  i=$((i + 1))
done
echo "end $i"

#### until-false-break
until false; do
  echo once
  break
done
echo after

#### for-over-words
for w in alpha beta gamma; do
  echo "w=$w"
done

#### for-glob-txt-files
printf one > one.txt
printf two > two.txt
printf skip > skip.log
for f in *.txt; do
  echo "file $f"
done

#### for-glob-no-match-literal
for f in *.nomatch; do
  echo "miss $f"
done
echo end

#### for-unquoted-variable-splits
list="p q r"
for w in $list; do
  echo "[$w]"
done

#### for-quoted-variable-one-word
items="one two three"
for a in "$items"; do
  echo "[$a]"
done

#### for-brace-range
for i in {1..4}; do
  echo "n$i"
done

#### for-positional-args-after-set
set -- "one two" three
for a in "$@"; do
  echo "[$a]"
done

#### for-c-style-simple
for ((i = 0; i < 3; i++)); do
  echo "c$i"
done

#### for-c-style-two-variables
for ((i = 0, j = 5; i < j; i += 2, j -= 1)); do
  echo "$i $j"
done

#### for-c-style-condition-false
for ((; 0; )); do
  echo never
done
echo after

#### break-inner-loop-only
for i in 1 2 3; do
  for j in a b c; do
    if [ "$j" = b ]; then
      break
    fi
    echo "$i$j"
  done
done

#### continue-inner-loop-only
for i in 1 2; do
  for j in 1 2 3; do
    if [ "$j" -eq 2 ]; then
      continue
    fi
    echo "$i-$j"
  done
done

#### break-level-two
for i in 1 2 3; do
  for j in 1 2 3 4; do
    if [ "$j" -eq 2 ]; then
      break 2
    fi
    echo "$i$j"
  done
  echo "outer $i"
done

#### continue-level-two
for i in 1 2 3; do
  for j in a b; do
    if [ "$i" -eq 2 ]; then
      continue 2
    fi
    echo "$i$j"
  done
done

#### break-while-inside-for
for n in 2 3; do
  c=0
  while [ "$c" -lt "$n" ]; do
    c=$((c + 1))
    if [ "$c" -eq 2 ]; then
      break
    fi
    echo "$n:$c"
  done
done

#### case-exact-and-star
for x in cat dog bird; do
  case $x in
    cat)
      echo feline
      ;;
    dog)
      echo canine
      ;;
    *)
      echo other
      ;;
  esac
done

#### case-suffix-globs
for f in notes.txt data.log misc.md; do
  case $f in
    *.txt)
      echo text
      ;;
    *.log)
      echo log
      ;;
    *)
      echo unknown
      ;;
  esac
done

#### case-bracket-classes
for s in a5 X9 zz 7x; do
  case $s in
    [a-z][0-9])
      echo "lower-digit $s"
      ;;
    [A-Z][0-9])
      echo "upper-digit $s"
      ;;
    *)
      echo "plain $s"
      ;;
  esac
done

#### case-alternation-pipe
for ans in y YES maybe; do
  case $ans in
    y|Y|yes|YES)
      echo affirmative
      ;;
    *)
      echo negative
      ;;
  esac
done

#### case-fallthrough-terminator
case 1 in
  1)
    echo one
    ;&
  2)
    echo two
    ;&
  3)
    echo three
    ;;
esac

#### case-test-all-terminator
case ab in
  a*)
    echo A
    ;;&
  *b)
    echo B
    ;;&
  *)
    echo Z
    ;;
esac

#### case-quoted-variable-with-space
v="hello world"
case $v in
  "hello world")
    echo exact
    ;;
  hello*)
    echo prefix
    ;;
  *)
    echo none
    ;;
esac

#### nested-loops-product-rows
for i in 1 2 3; do
  row=""
  for j in 1 2 3; do
    row="$row $((i * j))"
  done
  echo "row:$row"
done

#### nested-for-while-dots
for n in 3 1 2; do
  c=$n
  while [ "$c" -gt 0 ]; do
    printf '.'
    c=$((c - 1))
  done
  echo " n=$n"
done

#### nested-if-parity-in-loops
for i in 1 2; do
  for j in 1 2 3; do
    if [[ $((i * j % 2)) -eq 0 ]]; then
      echo "$i $j even"
    else
      echo "$i $j odd"
    fi
  done
done

#### function-positional-params
greet() {
  echo "hello $1 $2"
  echo "args $#"
}
greet world bash

#### function-shift-and-special-params
show() {
  echo "first $1"
  shift
  echo "rest $*"
  echo "count now $#"
}
show a b c

#### function-return-status
is_even() {
  if (( $1 % 2 == 0 )); then
    return 0
  fi
  return 1
}
if is_even 4; then
  echo four-even
fi
is_even 3 || echo three-odd

#### function-recursion-factorial
fact() {
  local n=$1
  if [ "$n" -le 1 ]; then
    printf '1'
    return 0
  fi
  local sub
  sub=$(fact $((n - 1)))
  printf '%s' "$((n * sub))"
}
fact 5
echo

#### function-recursion-countdown-errexit
set -euo pipefail
countdown() {
  local n=$1
  if [ "$n" -eq 0 ]; then
    echo blast
    return 0
  fi
  echo "$n"
  countdown "$((n - 1))"
}
countdown 3

#### function-local-scope
v=outer
f() {
  local v=inner
  echo "in f: $v"
}
f
echo "after f: $v"

#### function-array-parameter
collect() {
  local arr=("$@")
  arr+=("extra")
  echo "len ${#arr[@]}"
  echo "all ${arr[*]}"
}
collect x y

#### function-default-parameter
hello() {
  local name=${1:-world}
  echo "hi $name"
}
hello
hello koa

#### function-pipeline-while-read
gen() {
  printf '%s\n' one two three
}
gen | while IFS= read -r line; do
  echo "got $line"
done

#### brace-group-in-pipeline
{
  echo a
  echo b
} | while IFS= read -r line; do
  echo "got $line"
done

#### brace-group-stderr-redirect
{
  echo visible
  echo hidden >&2
} 2>/dev/null
echo after

#### group-command-substitution-capture
x=$({
  echo grp
  echo line2
})
echo "captured: $x"

#### subshell-variable-isolation
v=1
(
  v=2
  echo "inner $v"
)
echo "outer $v"

#### subshell-cd-isolation
mkdir -p dir1
(
  cd dir1
  echo "inside"
)
echo "after"
if [ -d dir1 ]; then
  echo "dir1 still here"
fi

#### subshell-exit-status
(
  exit 3
)
echo "status $?"

#### subshell-pipefail-status
set -o pipefail
(
  false | true
)
echo "rc $?"

#### trap-exit-handler
trap 'echo bye' EXIT
echo main

#### negation-of-false
! false
echo "rc $?"

#### negation-bash-test-in-if
if ! [[ -z "x" ]]; then
  echo not-empty
fi

#### negation-pipeline-status
! true | false
echo "rc $?"

#### and-chain-then-or
true && echo a && true || echo b

#### or-chain-fallback
false || echo fallback
echo "rc $?"

#### errexit-or-recovery
set -e
false || echo recovered
echo survived
