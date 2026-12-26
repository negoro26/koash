#### arith-unset-variable-under-nounset-expansion
set -u
echo $((zz))
echo after

#### arith-unset-variable-under-nounset-command
set -u
(( zz ))
echo after

#### arith-division-by-zero-aborts-rest-of-line
echo $((1/0)); echo same-line
echo next-line

#### arith-modulo-by-zero-aborts-rest-of-line
echo $((7 % 0)); echo same-line
echo next-line

#### arith-negative-exponent-aborts-rest-of-line
echo $((2 ** -1)); echo same-line
echo next-line

#### arith-non-numeric-variable-aborts-rest-of-line
s='Hello World'
echo $((s)); echo same-line
echo next-line

#### arith-empty-operand-aborts-rest-of-line
x=
echo $((3 >= x + $x)); echo same-line
echo next-line

#### arith-compound-assign-reads-lhs-first
x=3
echo $((x += x = 1)) $x
y=2
echo $((y <<= y = 3)) $y

#### arith-ternary-middle-accepts-comma
echo $((1 ? 2, 3 : 4))
echo $((0 ? 2, 3 : 4, 5))

#### arith-backtick-substitution-inside
echo $(( `echo 5` + 1 ))

#### arith-legacy-bracket-form
n=41
echo $[n+1]

#### arith-text-with-adjacent-expansions-joins-after-expansion
n= x=
echo $(($n $x))
a=1f
echo $((0x$a))
a=3 b=4 op=+
echo $(($a $op $b))
echo $((${a}${b}))
echo $(( $a $op $b * 2 ))

#### arith-expansion-yielding-empty-operand-aborts-rest-of-line
n=
echo $(($n +)); echo same-line
echo next-line

#### arith-command-joins-expansions-before-parsing
n=1 op=-
(( $n $op 1 )); echo "rc=$?"
(( $n $op 0 )); echo "rc=$?"

#### arith-hex-prefix-without-digits-is-zero
echo $((0x)) $((0X + 1)) $((0x,1))
x=0x
echo $((x + 1))
echo $((0x$undefined_name))

#### arith-expansions-substitute-as-text
x=3 v=1+2
echo $(($n + $x)) $(($n - $x))
echo $((3 * $v))
echo $(( 0 ? 1 : $(echo untaken-branch-still-expands >&2; echo 5) ))

#### arith-ternary-else-branch-excludes-assignment
x=5
echo $(( 0 ? 2 : x ? 7 : 8 )) $(( x = 0 ? 1 : 2 )) $x

#### arith-assignment-after-ternary-else-is-non-variable-assignment
## koa-divergence: koa parses the whole script, arithmetic included, before anything runs, so its policy sees every command first; this assignment fails that parse, bash finds it only on evaluating the line
## koa-status: 2
echo "$((8 ? y : x <<= 7))"

#### arith-double-sign-before-a-non-variable-is-two-unary-operators
x=5
echo $((--32)) $((++3)) $((!--3)) $((2 ** --3)) $((- - x)) $((--(x)))
echo $((---x)) $x $((+++x)) $x $((-- x)) $x $((1 - --x)) $x

#### let-arguments-are-not-parameter-expanded
x=3
let 'v = $x'; echo "rc=$? v=${v-}"
let 'w = ${x}'; echo "rc=$? w=${w-}"
let 'u = 5 $x'; echo "rc=$? u=${u-}"
let 'a[$x] = 4'; echo "rc=$? ${a[3]-}"

#### let-keeps-assignments-before-a-syntax-error
let 'v = 256) 2#1010'; echo "rc=$? v=${v-}"
let 'w = 13 0'; echo "rc=$? w=${w-}"
let 's = 1, t = 2 +'; echo "rc=$? s=${s-} t=${t-}"
let 'k = (3'; echo "rc=$? k=${k-}"
let 'p = x++ )'; echo "rc=$? x=${x-} p=${p-}"

#### let-postfix-decrement-after-blank
let 'v --y 3'; echo "rc=$? v=${v-}"
let 'w +++y 31'; echo "rc=$? w=${w-}"

#### let-discards-the-item-with-an-invalid-assignment-or-number
let 'v = (31)+= -10'; echo "rc=$? v=${v-}"
let 'v = 10 = y'; echo "rc=$? v=${v-}"
let 'v = 16 ? y : y 1#1'; echo "rc=$? v=${v-}"
let 'v = 5, w = (31)+= 1'; echo "rc=$? v=${v-} w=${w-}"
