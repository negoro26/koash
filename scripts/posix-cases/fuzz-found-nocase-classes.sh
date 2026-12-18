#### nocasematch-posix-classes-are-not-folded-in-conditionals
shopt -s nocasematch
for c in alpha digit alnum upper lower space punct xdigit blank cntrl print graph; do
  out=
  for s in a A z Z 0 f F _ ' ' $'\t' '~'; do
    [[ $s == [[:$c:]] ]]; out+=$?
    [[ $s == [^[:$c:]] ]]; out+=$?
    [[ $s == [[:$c:]a] ]]; out+=$?
  done
  echo "$c $out"
done

#### nocasematch-posix-classes-are-not-folded-in-case
shopt -s nocasematch
for c in alpha digit alnum upper lower space punct xdigit blank cntrl print graph; do
  out=
  for s in a A z Z 0 f F _ ' ' $'\t' '~'; do
    case $s in [[:$c:]]) out+=y;; *) out+=n;; esac
    case $s in [^[:$c:]]) out+=y;; *) out+=n;; esac
    case $s in [[:$c:]b]) out+=y;; *) out+=n;; esac
  done
  echo "$c $out"
done

#### nocasematch-posix-classes-in-pattern-substitution
shopt -s nocasematch
v='aAbB1 _'
for c in alpha digit alnum upper lower space punct xdigit blank cntrl print graph; do
  echo "$c ${v//[[:$c:]]/.} ${v//[^[:$c:]]/.}"
done

#### nocasematch-ranges-and-literals-fold-next-to-classes
shopt -s nocasematch
[[ B == [a-c[:digit:]] ]]; echo $?
[[ b == [A-C[:digit:]] ]]; echo $?
[[ 5 == [a-c[:digit:]] ]]; echo $?
[[ B == [[:upper:]a] ]]; echo $?
[[ A == [[:lower:]b] ]]; echo $?
case B in [[:lower:]b]) echo y;; *) echo n;; esac

#### nocaseglob-posix-classes-are-not-folded
shopt -s nocaseglob
touch a A z Z 0 _ f F
for c in alpha digit alnum upper lower space punct xdigit blank cntrl print graph; do
  echo "$c: [[:$c:]]: " [[:$c:]] "neg:" [^[:$c:]] "mix:" [[:$c:]a]
done

#### nocaseglob-ranges-and-literals-fold
shopt -s nocaseglob
touch a A b B 1
echo [a-b] [A-B] [!a] [^A] [[:digit:]a] ?

#### glob-bracket-expression-split-across-literal-and-expansion
touch a A 0
c=a; echo [$c] [^$c] x$c
c=alpha; echo [[:$c:]] [[:${c}:]]
c=:; echo [[:alpha$c]]
