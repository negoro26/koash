#### single-vs-double-quote-vars
set -euo pipefail
name='world'
greet='hi'
printf '%s\n' '$name'
printf '%s\n' "$greet $name"
printf '%s\n' 'a $b `c` "d" \e'
printf '%s\n' "a \$b \`c\` \"d\" \\e"

#### single-quote-verbatim
set -euo pipefail
v='not $HOME, not $(echo hi), not `echo hi`, not "q", not \n'
printf '<%s>\n' "$v"
s='it'\''s here'
printf '<%s>\n' "$s"

#### dollar-single-quote-escapes
set -euo pipefail
printf '%s\n' $'tab\there'
printf '%s\n' $'line1\nline2'
printf '%s\n' $'hex\x41\x42 dec\101'
printf '%s\n' $'quote\"inside' $'back\\slash'
printf '%s\n' $'uni\u0041'

#### backslash-escapes-unquoted
set -euo pipefail
rm -rf sandbox
mkdir sandbox
cd sandbox
touch 'a b.txt' x.txt
printf '%s\n' a\$b a\ b \$HOME \\ \* \?
printf '%s\n' 'a b.txt'

#### double-quote-escape-rules
set -euo pipefail
printf '%s\n' "a\nb" "a\tb" "a\\b" "a\"b" "a\$b" "a\`b"
printf '%s\n' "tick `printf inner` end"

#### dquote-command-substitution
set -euo pipefail
name='agent'
printf '%s\n' "hello $name"
printf '%s\n' "$(printf 'nested %s' out)"
printf '%s\n' "back `printf tick` end"
sub=$(printf '%s\n' l1 l2 l3)
printf '<%s>\n' "$sub"

#### quote-glob-distinction
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
touch a.txt b.txt c.log
printf '%s\n' *.txt
printf '%s\n' "*.txt"
printf '%s\n' [ab].txt
printf '%s\n' "[ab].txt"

#### nested-quote-contexts
set -euo pipefail
x='outer'
sq='inner-sq'
printf '%s\n' "she said 'hi $x' ok"
printf '%s\n' "$(printf '%s\n' "inner \"dq\" '$sq'")"
printf '%s\n' "prefix${x}suffix"

#### ifsplit-default-unquoted
set -euo pipefail
v=$(printf 'one two\tthree four\n')
printf '[%s]\n' $v
printf '[%s]\n' "$v"
set -- $v
printf 'argc=%s\n' "$#"

#### ifsplit-custom-colon
set -euo pipefail
pathspec='/usr/local/bin:/usr/bin:/bin'
IFS=':'
set -- $pathspec
printf 'pathspec-argc=%s\n' "$#"
printf '<%s>\n' "$1" "$2" "$3"
s='a::b:'
set -- $s
printf 'colon-argc=%s\n' "$#"
printf '<%s>' "$@"
printf '\n'
s2=':c:d'
set -- $s2
printf 'lead-argc=%s\n' "$#"
printf '<%s>' "$@"
printf '\n'

#### ifsplit-command-substitution
set -euo pipefail
listing=$(printf '%s\n' alpha beta gamma)
printf '[%s]\n' $listing
set -- $listing
printf 'argc=%s\n' "$#"
quoted=$(printf '%s\n' 'two words' 'one')
printf '<%s>\n' "$quoted"
printf '[%s]\n' $quoted

#### ifsplit-read-loop
set -euo pipefail
rm -f data.txt
cat > data.txt <<EOF
alice:30:engineer
bob:25:designer
EOF
while IFS=: read -r name age role; do
  printf '%s|%s|%s\n' "$name" "$age" "$role"
done < data.txt
printf '  pad left\n' | while IFS= read -r line; do
  printf '[%s]\n' "$line"
done

#### ifsplit-empty-and-whitespace-ifs
set -euo pipefail
v='  spaced  words  '
printf '[%s]\n' $v
IFS=''
set -- $v
printf 'emptyifs-argc=%s\n' "$#"
printf '<%s>\n' "$1"
IFS=$' \t'
set -- $v
printf 'ws-argc=%s\n' "$#"
printf '<%s>\n' "$@"

#### ifsplit-command-position-glob
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
touch p1.txt p2.txt
cmds='printf %s\n alpha'
$cmds
files='*.txt'
printf '[%s]\n' $files
set -- $files
printf 'argc=%s\n' "$#"
printf '[%s]\n' "$@"

#### at-quoted-preserves-args
set -euo pipefail
show() {
  printf 'argc=%s\n' "$#"
  printf '<%s>' "$@"
  printf '\n'
}
show one 'two words' three
set -- 'a b' 'c d'
show "$@"

#### star-joins-with-ifs
set -euo pipefail
show() {
  printf '<%s>\n' "$*"
}
IFS=':'
show one 'two words' three
show
IFS=' '
show alpha beta
unset IFS

#### at-unquoted-splits
set -euo pipefail
set -- one 'two three' four
printf 'argc=%s\n' "$#"
printf '[%s]\n' $@
printf '[%s]\n' "$@"
printf '[%s]\n' "$*"
printf '[%s]\n' ${@}

#### zero-args-edge
set -euo pipefail
set --
printf 'argc=%s\n' "$#"
printf '[%s]' "$@"
printf '\n'
printf '[%s]\n' "$*"
show() { printf 'inner-argc=%s\n' "$#"; }
show
show ''

#### shift-and-slice-args
set -euo pipefail
set -- first second third fourth
printf '<%s>\n' "${@:2}"
printf '<%s>\n' "${@:2:2}"
shift
printf '<%s>\n' "$@"
shift 2
printf 'argc=%s\n' "$#"
printf '<%s>\n' "$@"

#### unset-vs-empty-expand
unset empty_var
empty_var=''
printf '[%s]\n' "$empty_var"
printf '[%s][%s]\n' "${empty_var+set}" "${unset_var+set}"
printf '[%s]\n' ${empty_var} ${unset_var}
if [ -z "$empty_var" ]; then printf 'bracket-empty\n'; fi
if [[ -z "$empty_var" ]]; then printf 'dbrace-empty\n'; fi

#### nounset-unset-aborts
set -euo pipefail
printf 'before\n'
printf '[%s]\n' "$never_set"
printf 'after\n'

#### nounset-defaults-survive
set -euo pipefail
printf '[%s]\n' "${host:-localhost}" "${port:=8080}" "${unset1:+yes}"
printf 'port-now=%s\n' "$port"
set -- a
printf '[%s]\n' "${2:-positional}"

#### empty-var-in-tests
set -euo pipefail
v=''
if [ -z "$v" ]; then printf 'bracket-z\n'; fi
if [[ -z "$v" ]]; then printf 'dbrace-z\n'; fi
if [[ "$v" == "" ]]; then printf 'dbrace-empty\n'; fi
unset w
if [[ -z "${w:-}" ]]; then printf 'unset-default-z\n'; fi
printf 'len=%s\n' "${#v}"

#### colon-default
set -euo pipefail
unset u
e=''
s='S'
printf '[%s][%s][%s]\n' "${u:-D}" "${e:-D}" "${s:-D}"
printf 'u-still:[%s]\n' "${u-unset}"
printf '[%s]\n' "${u:-${s}-x}"

#### no-colon-default
set -euo pipefail
unset u
e=''
s='S'
printf '[%s][%s][%s]\n' "${u-D}" "${e-D}" "${s-D}"
printf 'e-is-set:%s\n' "${e+set}"

#### assign-default
set -euo pipefail
unset u
e=''
printf '[%s]\n' "${u:=A}" "${e:=B}"
printf 'u=%s e=%s\n' "$u" "$e"
unset count
printf '[%s]\n' "${count:=3}"
printf 'count=%s\n' "$count"

#### error-default-unset
set -euo pipefail
unset cfg
printf 'before\n'
printf '[%s]\n' "${cfg:?cfg must be set}"
printf 'after\n'

#### error-default-set-ok
set -euo pipefail
cfg='present'
printf '[%s]\n' "${cfg:?cfg must be set}"
printf 'note-to-stderr\n' >&2
printf 'end\n'

#### plus-substitution
set -euo pipefail
unset u
e=''
s='S'
printf '[%s][%s][%s]\n' "${u:+Y}" "${e:+Y}" "${s:+Y}"
printf '[%s]\n' "${s:+val=$s}"
printf 'after:[%s]\n' "${u:+never}"

#### length-basic
set -euo pipefail
v='hello'
empty=''
printf '%s\n' "${#v}" "${#empty}"
n=${#v}
printf 'doubled=%s\n' "$(( n * 2 ))"

#### length-loop-chars
set -euo pipefail
v='abcdef'
for (( i = 0; i < ${#v}; i++ )); do
  printf '%s\n' "${v:i:1}"
done
printf 'joined=%s\n' "${v:0:3}${v:3:3}"

#### length-array-elems
set -euo pipefail
a=('x' 'yy' 'zzz')
printf '%s\n' "${#a[@]}" "${#a}" "${#a[0]}" "${#a[2]}"
declare -A m=([k1]=v1 [k2]=v22)
printf '%s\n' "${#m[@]}"

#### strip-prefix-slash
set -euo pipefail
p='/usr/local/bin/koa'
printf '%s\n' "${p#*/}" "${p##*/}" "${p%/*}"

#### strip-suffix-ext
set -euo pipefail
f='archive.tar.gz'
printf '%s\n' "${f%.*}" "${f%%.*}" "${f#*.}" "${f##*.}"

#### strip-glob-patterns
set -euo pipefail
v='prefix-value'
printf '%s\n' "${v#*-}" "${v%-*}" "${v%%-*}" "${v#p*}" "${v#?}"

#### strip-shortest-match
set -euo pipefail
v='hello world'
printf '[%s]\n' "${v#h*e}" "${v#h*l}"
w='abcabd'
printf '%s\n' "${w#ab}" "${w#a*b}"

#### strip-nomatch-unchanged
set -euo pipefail
v='hello'
printf '[%s]\n' "${v#z}" "${v%x}" "${v%z}" "${v#h*Z}"
printf '%s\n' "${v%l*o}" "${v#he?}"

#### strip-path-case-dispatch
set -euo pipefail
path='/home/user/projects/koash/scripts/expansion.sh'
printf '%s\n' "${path##*/}" "${path%/*}" "${path%.*}" "${path##*.}"
file='expansion.sh'
case "$file" in
  *.sh) kind='script' ;;
  *.txt) kind='text' ;;
  *) kind='other' ;;
esac
printf '%s:%s\n' "$file" "$kind"

#### substring-offsets
set -euo pipefail
v='0123456789'
printf '%s\n' "${v:2}" "${v:2:3}" "${v: -2}" "${v: -3:2}" "${v:0:1}" "${v:9:1}"

#### substring-dynamic
set -euo pipefail
v='abcdefghij'
start=2
len=4
tail2=$(( ${#v} - 2 ))
printf '%s\n' "${v:$start:$len}" "${v:$start}" "${v:$tail2}" "${v:0:${#v}}"

#### replace-first-all
set -euo pipefail
v='banana'
printf '%s\n' "${v/a/A}" "${v//a/A}" "${v//an/-}" "${v/b/B}" "${v//b/B}"

#### replace-anchored
set -euo pipefail
v='hello world hello'
printf '%s\n' "${v/#h/H}" "${v/%o/O}" "${v//o/0}" "${v//l/L}"

#### replace-pattern-class
set -euo pipefail
v='a1b2c3'
printf '%s\n' "${v//[0-9]/#}" "${v//[a-c]/X}" "${v//[^0-9]/-}"
w='one two one'
printf '%s\n' "${w//one/1}"

#### replace-empty-and-nomatch
set -euo pipefail
v='hello'
printf '[%s]\n' "${v/z/Z}" "${v//z/Z}"
printf '%s\n' "${v//l/}" "${v/l/}" "${v// /_}"

#### case-convert-whole
set -euo pipefail
v='hELLO wORLD'
printf '[%s]\n' "${v^^}" "${v,,}" "${v^}" "${v^l}"

#### case-convert-pattern
set -euo pipefail
v='hello world'
V='HELLO WORLD'
printf '[%s]\n' "${v^[hw]}" "${v^^[lo]}" "${v^^[a-m]}" "${V,,[EL]}" "${V,[H]}" "${V,[x]}"
printf '[%s]\n' "${v^^?}" "${v^^*}" "${v^ }" "${v^^ }"
p=l
printf '[%s]\n' "${v^^$p}" "${v^^"l"}" "${v^^\l}" "${v^^[!l]}"
arr=(abc bcd)
printf '[%s]\n' "${arr[@]^b}" "${arr[@]^^[bc]}"
set -- aXb cYd
printf '[%s]\n' "${1,,[X]}" "${@^^[ac]}"

#### case-convert-elements
set -euo pipefail
names=('alice' 'BOB' 'caRoL')
for n in "${names[@]}"; do
  printf '%s\n' "${n,}"
done
mixed='MixED Case TeXt'
printf '%s\n' "${mixed^^}"
printf '%s\n' "${mixed,,}"

#### case-convert-empty-unset
set -eo pipefail
unset u
e=''
printf '[%s][%s]\n' "${u^^}" "${e^^}"
printf '[%s]\n' "${e,,}"
v='x'
printf '[%s]\n' "${v^}" "${v^^}"

#### indirect-simple
set -euo pipefail
greeting='hello'
name='greeting'
printf '%s\n' "${!name}"
greeting2='world'
other=greeting2
printf '%s\n' "${!other}"
printf '%s\n' "${!name} ${!other}"

#### indirect-default-array
set -euo pipefail
unset missing
name='missing'
printf '[%s]\n' "${!name:-fallback}"
arr=(one two)
an='arr'
printf '%s\n' "${!an}"
pre1=aa
pre2=bb
printf '%s\n' ${!pre*} | sort

#### indirect-operators
set -euo pipefail
x=y
y=hello
printf '[%s]\n' "${!x:-d}" "${!x-d}" "${!x:+a}" "${!x+a}" "${!x#h}" "${!x%o}" "${!x:1:2}" "${!x/l/L}" "${!x^^}" "${!x@Q}" "${!x:?no}"
y=
printf '[%s]\n' "${!x:-d}" "${!x-d}" "${!x:+a}" "${!x+a}"
unset y
printf '[%s]\n' "${!x:-d}" "${!x-d}" "${!x:+a}" "${!x+a}"
set -- x
y=7
printf '[%s]\n' "${!1:-q}" "${!1-}" "${!1#7}"
arr=(p q r)
ref='arr[1]'
printf '[%s]\n' "${!ref:-d}" "${!ref#q}"
unset 'arr[1]'
printf '[%s]\n' "${!ref:-d}"
(set -u; unset y; echo "${!x-ok}")
(set -u; unset y; echo "${!x}"; echo reached) || echo "rc=$?"

#### indirect-prefix-names
set -euo pipefail
zz1=1
zz2=
zy=3
declare -a zza=(1 2)
unset zz1
zz1=a
printf '[%s]\n' ${!zz*}
printf '[%s]\n' "${!zz@}"
printf '[%s]\n' "${!zz*}"
printf '[%s]\n' ${!zy*} "${!nomatch*}" "${!nomatch@}"
IFS=:
printf '[%s]\n' "${!zz*}" ${!zz@}
unset IFS
set -- ${!zz*}
echo $#
set -- "${!zz@}"
echo $#
set -- "${!zz*}"
echo $#
for n in "${!zz@}"; do echo "<$n>"; done
(set -u; echo "${!qq*}" ${!qq@}; echo reached)

#### indirect-arith
set -euo pipefail
x='42'
name='x'
printf '%s\n' "$(( ${!name} + 1 ))"
v=${!name}
printf '%s\n' "$(( v * 2 ))"
y=3
ref='y'
printf '%s\n' "${!ref}" "$(( ${!ref} + ${!name} ))"

#### brace-lists
set -euo pipefail
printf '%s ' {a,b,c}
printf '\n'
printf '%s\n' {1,2}{x,y}
printf '<%s>\n' pre{a,l}post{1,2}
printf '%s\n' a{b,c}

#### brace-ranges
set -euo pipefail
printf '%s\n' {1..5}
printf '%s\n' {a..e}
printf '%s\n' {8..2..2}
printf '%s\n' {08..10}
printf '%s\n' {5..1}
printf '%s\n' {1..1}

#### brace-nested
set -euo pipefail
printf '%s\n' {a,b{c,d}}
printf '%s\n' pre{1..3}mid{a,b}post
printf '%s\n' {z..a..2}

#### brace-literal-when-not
set -euo pipefail
printf '%s\n' '{a,b}' '{1..3}' 'a{b'
printf '%s\n' '{a}' '{'
printf '%s\n' x{a,}y
printf '%s\n' {a..c}

#### brace-in-for-touch
set -euo pipefail
rm -rf sandbox
mkdir sandbox
cd sandbox
for f in report{1..3}.md; do
  printf 'body %s\n' "$f" > "$f"
done
printf '%s\n' report*.md
while IFS= read -r line; do
  printf 'read:%s\n' "$line"
done < report2.md
printf 'for-done\n'

#### tilde-unquoted-vs-quoted
set -euo pipefail
if [[ ~ == "$HOME" ]]; then printf 'tilde-eq-home\n'; fi
t='~'
if [[ "$t" == '~' ]]; then printf 'var-tilde-literal\n'; fi
printf '%s\n' 'a~/b'
if [[ -d ~ ]]; then printf 'home-is-dir\n'; fi
printf '%s\n' "~"

#### tilde-assign-and-args
set -euo pipefail
v=~/subdir
if [[ "$v" == "$HOME/subdir" ]]; then printf 'assign-tilde-ok\n'; fi
printf '%s\n' "${v#"$HOME"}"
w="~/quoted"
printf '%s\n' "$w"
u=~
if [[ "$u" == "$HOME" ]]; then printf 'bare-tilde-ok\n'; fi

#### tilde-no-expand-mid-word
set -euo pipefail
printf '%s\n' 'a~/b' 'c~d'
f=~/documents/file.txt
printf '%s\n' "${f##*/}"
g='~/not-tilde'
printf '%s\n' "$g"
case "$g" in
  '~'*) printf 'literal-tilde-prefix\n' ;;
esac

#### glob-star-basics
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
touch a.txt b.txt c.log .hidden.txt
printf '%s\n' *.txt
printf '%s\n' *.log
printf '%s\n' *
printf '%s\n' a*

#### glob-question-mark
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
touch a1.txt a22.txt a3.txt b1.txt xyz
printf '%s\n' ?1.txt
printf '%s\n' a?.txt
printf '%s\n' a2?.txt
printf '%s\n' ???

#### glob-brackets
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
touch apple.txt apricot.txt banana.txt cherry.txt
printf '%s\n' [ab]*.txt
printf '%s\n' [!ab]*.txt
printf '%s\n' [a-c]*.txt
printf '%s\n' [^ac]*.txt

#### glob-no-match-literal
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
touch only.txt
grep -q nomatch nowhere.txt 2>/dev/null || true
printf '%s\n' *.nomatch
mkdir emptydir
printf '%s\n' emptydir/*
shopt -s nullglob
matches=( *.xyz )
printf 'count=%s\n' "${#matches[@]}"
shopt -u nullglob
printf '%s\n' *.xyz

#### glob-for-heredoc-read
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
cat > notes.txt <<EOF
first line
second line
EOF
printf 'single\n' > one.txt
trap 'rm -f tmpfile; printf "cleanup-done\n"' EXIT
printf 'x' > tmpfile
for f in *.txt; do
  printf 'file:%s\n' "$f"
  while IFS= read -r line; do
    printf '  line:%s\n' "$line"
  done < "$f"
done
printf 'done\n'

#### glob-in-variable
set -euo pipefail
export LC_ALL=C
rm -rf sandbox
mkdir sandbox
cd sandbox
touch alpha.txt beta.txt gamma.md
p='*.txt'
printf '%s\n' $p
printf '%s\n' "$p"
q='[ab]*'
printf '%s\n' ${q}
set -- $p
printf 'argc=%s\n' "$#"
r='gamma.*'
printf '%s\n' $r

#### arith-basic-ops
set -euo pipefail
printf '%s\n' $(( 2 + 3 )) $(( 10 - 4 )) $(( 3 * 7 )) $(( 10 / 3 )) $(( 10 % 3 )) $(( 2 ** 10 ))

#### arith-precedence
set -euo pipefail
printf '%s\n' $(( 2 + 3 * 4 )) $(( ( 2 + 3 ) * 4 )) $(( 2 ** 3 ** 2 )) $(( 100 / 5 / 2 )) $(( 10 - 2 - 3 )) $(( 2 * 3 + 4 * 5 ))

#### arith-unary-and-neg
set -euo pipefail
printf '%s\n' $(( -5 + 3 )) $(( - -5 )) $(( ! 0 )) $(( ! 5 )) $(( -7 / 2 )) $(( -7 % 3 )) $((-2**2))

#### arith-inc-dec
set -euo pipefail
i=1
(( i++ ))
printf 'post:%s\n' "$i"
(( ++i ))
printf 'pre:%s\n' "$i"
(( i-- ))
printf 'post2:%s\n' "$i"
(( --i ))
printf 'pre2:%s\n' "$i"
j=0
(( j++ )) || printf 'zero-post-status\n'
(( ++j )) && printf 'pre-status-ok\n'

#### arith-plus-assign-string-vs-int
set -euo pipefail
x=10
x+=5
printf 'string-append:%s\n' "$x"
declare -i y=10
y+=5
printf 'int-add:%s\n' "$y"
arr=(a b)
arr+=(c)
printf 'arr-append:%s\n' "${arr[*]}"
z=2
(( z += 3 ))
(( z *= 2 ))
printf 'paren-add-mul:%s\n' "$z"

#### arith-assign-ops-paren
set -euo pipefail
x=12
(( x -= 3 )); printf 'sub:%s\n' "$x"
(( x *= 2 )); printf 'mul:%s\n' "$x"
(( x /= 4 )); printf 'div:%s\n' "$x"
(( x %= 7 )); printf 'mod:%s\n' "$x"
(( x <<= 1 )); printf 'shl:%s\n' "$x"
(( x >>= 1 )); printf 'shr:%s\n' "$x"
(( x &= 6 )); printf 'and:%s\n' "$x"
(( x |= 3 )); printf 'or:%s\n' "$x"
(( x ^= 5 )); printf 'xor:%s\n' "$x"

#### arith-comparisons
set -euo pipefail
(( 3 > 2 )) && printf 'gt\n'
(( 3 < 2 )) || printf 'not-lt\n'
(( 2 == 2 )) && printf 'eq\n'
(( 2 != 3 )) && printf 'ne\n'
(( 5 >= 5 )) && printf 'ge\n'
(( 4 <= 3 )) || printf 'not-le\n'
a=7
b=7
(( a == b )) && printf 'var-eq\n'

#### arith-logical-ops
set -euo pipefail
(( 1 && 1 )) && printf 'and-true\n'
(( 1 || 0 )) && printf 'or-true\n'
(( ! 0 )) && printf 'not-zero\n'
(( 1 && 0 || 1 )) && printf 'prec-ok\n'
(( 0 || 0 )) || printf 'or-false\n'
(( 2 && 3 )) && printf 'nonzero-truthy\n'

#### arith-ternary
set -euo pipefail
a=5
b=9
(( m = a > b ? 100 : 200 ))
printf 'm=%s\n' "$m"
(( n = a > b ? ( a > 3 ? 1 : 2 ) : 3 ))
printf 'n=%s\n' "$n"
printf '%s\n' $(( a > b ? 10 : 20 ))
c=4
(( r = c % 2 == 0 ? 1 : 0 ))
printf 'r=%s\n' "$r"

#### arith-comma
set -euo pipefail
(( x = 1, y = x + 1, z = x + y ))
printf 'xyz:%s %s %s\n' "$x" "$y" "$z"
printf '%s\n' $(( p = 2, q = p * 3, p + q ))
for (( i = 0, j = 10; i < j; i += 5, j -= 2 )); do
  printf 'pair:%s:%s\n' "$i" "$j"
done

#### arith-hex-octal-literals
set -euo pipefail
printf '%s\n' $(( 0x10 )) $(( 0xff + 1 )) $(( 020 )) $(( 0x10 + 020 )) $(( 017 )) $(( 0777 ))

#### arith-base-n
set -euo pipefail
printf '%s\n' $(( 2#1010 )) $(( 8#17 )) $(( 16#ff )) $(( 36#z )) $(( 3#22 )) $(( 2#1111 + 1 ))

#### arith-divzero-expansion-status
set -uo pipefail
printf 'before\n'
out=$(printf '%s\n' $(( 10 / 0 ))) || printf 'expansion-status=%s\n' "$?"
printf 'after out=[%s]\n' "$out"

#### arith-divzero-paren-let-status
set -uo pipefail
printf 'before\n'
(( 1 / 0 )) 2>/dev/null || printf 'paren-status=%s\n' "$?"
let 'q = 10 / 0' 2>/dev/null || printf 'let-status=%s\n' "$?"
printf 'after\n'

#### arith-paren-status
set -uo pipefail
(( 0 )) || printf 'zero-is-false\n'
(( 1 )) && printf 'one-is-true\n'
v=5
(( v )) && printf 'var-truthy\n'
w=0
(( w )) || printf 'zero-var-false\n'
(( v = 0 )) || printf 'assign-zero-false\n'
if (( 3 > 2 )); then printf 'if-true\n'; fi
printf 'status-ok\n'

#### arith-let
set -uo pipefail
let 'x = 2 + 3'
printf 'x=%s\n' "$x"
let 'y = x * 2'
printf 'y=%s\n' "$y"
let 'z = 10 % 3'
printf 'z=%s\n' "$z"
let 'q = ( x + y ) / 5'
printf 'q=%s\n' "$q"
let 'a = 0'
let 'a == 0' && printf 'let-eq-true\n'
let '1 > 2' || printf 'let-false-status\n'
let 'u = 7' && printf 'let-assign-status\n'

#### arith-for-c-style
set -euo pipefail
for (( i = 0; i < 5; i += 2 )); do
  printf '%s\n' "$i"
done
total=0
for (( i = 1; i <= 4; i++ )); do
  (( total += i ))
done
printf 'total=%s\n' "$total"
n=3
while (( n > 0 )); do
  printf 'n=%s\n' "$n"
  (( n-- ))
done
printf 'liftoff\n'

#### array-indexed-basic
set -euo pipefail
a=(one 'two words' three)
printf '%s\n' "${a[@]}"
printf '%s\n' "${a[0]}" "${a[1]}" "${a[2]}"
printf 'argc=%s\n' "${#a[@]}"
b=()
printf 'empty-argc=%s\n' "${#b[@]}"
printf '[%s]\n' "${b[@]}"

#### array-negative-index
set -euo pipefail
a=(alpha beta gamma delta)
printf '%s\n' "${a[-1]}" "${a[-2]}" "${a[-4]}"
printf '%s\n' "${a[@]:1:2}" "${a[@]: -1}" "${a[@]:2}"
c=([0]=x [3]=y [7]=z)
printf '%s\n' "${!c[@]}"
printf '%s\n' "${c[3]}"

#### array-append-grow
set -euo pipefail
a=(first)
a+=(second)
a+=('third element')
a[5]=sixth
printf '%s\n' "${a[@]}"
printf 'keys:%s\n' "${!a[@]}"
printf 'len=%s\n' "${#a[@]}"
declare -a nums=(1 2 3)
nums+=(4 5)
printf '%s\n' "${nums[@]}"

#### array-join-ifs
set -euo pipefail
a=(one 'two words' three)
printf '<%s>\n' "${a[*]}"
( IFS=','; printf '<%s>\n' "${a[*]}" )
( IFS=''; printf '<%s>\n' "${a[*]}" )
printf '[%s]\n' "${a[@]}"
sub=( "${a[@]:1}" )
printf '%s\n' "${sub[@]}"

#### array-read-lines
set -euo pipefail
rm -f lines.txt
cat > lines.txt <<EOF
alpha
beta gamma
EOF
declare -a parts=()
while IFS= read -r line; do
  parts+=("$line")
done < lines.txt
printf '%s\n' "${parts[@]}"
printf 'count=%s\n' "${#parts[@]}"
read -ra words <<< 'one  two three'
printf '<%s>' "${words[@]}"
printf '\n'

#### array-mapfile-cmdsub
set -euo pipefail
out=$(printf '%s\n' p q r)
arr=($out)
printf '%s\n' "${arr[@]}"
mapfile -t lines <<< "$(printf '%s\n' x y z)"
printf '%s\n' "${lines[@]}"
printf 'len=%s\n' "${#lines[@]}"

#### array-assoc-basic
set -euo pipefail
declare -A m
m[alpha]=1
m[beta]=2
m['key with space']='v three'
printf '%s\n' "${m[alpha]}" "${m[beta]}" "${m['key with space']}"
printf 'size=%s\n' "${#m[@]}"
declare -A pre=([z]=26 [a]=1 [m]=13)
printf '%s\n' "${pre[z]}" "${pre[a]}"

#### array-assoc-iterate-sorted
set -euo pipefail
export LC_ALL=C
declare -A m=([z]=26 [a]=1 [m]=13 [b]=2)
for k in $(printf '%s\n' "${!m[@]}" | sort); do
  printf '%s=%s\n' "$k" "${m[$k]}"
done
printf '%s\n' "${m[@]}" | sort
printf 'count=%s\n' "${#m[@]}"
m+=(["n"]=14 ["pi"]=3)
printf '%s\n' "${m[n]}" "${m[pi]}"
printf 'count2=%s\n' "${#m[@]}"

#### array-assoc-empty-setu-function
set -euo pipefail
show_items() {
  local -a items=("$@")
  local i=0
  while (( i < ${#items[@]} )); do
    printf '%s:%s\n' "$i" "${items[i]}"
    (( ++i ))
  done
  printf 'local-count=%s\n' "${#items[@]}"
}
show_items one 'two words' three
declare -A empty_map=()
printf '[%s]\n' "${!empty_map[@]}"
printf 'empty-size=%s\n' "${#empty_map[@]}"
empty_map+=(["k"]=v)
printf '%s\n' "${empty_map[k]}"
printf 'final-ok\n'

#### brace-product-over-the-word-limit-is-refused
## koa-divergence: koa refuses a brace product over 1048576 words with E_EXPANSION; bash 5.3.20 leaves the word literal and runs the command
## koa-stdout: refused
## koa-stdout: after
## koa-status: 0
if (echo {1..1000000}{1..1000000}) 2>/dev/null; then echo ran; else echo refused; fi
echo after

#### brace-bounds-beyond-int64-stay-literal
printf '%s\n' {1..99999999999999999999} {1..5..99999999999999999999}
printf '%s\n' {9223372036854775807..9223372036854775807}
printf '%s\n' {-9223372036854775808..-9223372036854775806}
printf '%s\n' {0..9223372036854775807..4611686018427387904}

#### brace-sequence-padded-beyond-the-formatter-limit
z=$(printf '%070000d' 0)
eval "echo {${z}1..2}" | md5sum
eval "echo {-${z}1..1}" | md5sum
eval "echo {${z}3..1}" | wc -c

#### command-substitution-drops-nul-bytes
exec 2>/dev/null
a=$(printf 'a\0b\n')
b=$(printf '\0\0\n')
c=$(printf 'x\0\ny\0\n\n')
printf '[%s] [%s] [%s]\n' "$a" "$b" "$c"
printf '%s' "${#a} ${#b} ${#c}"
echo
