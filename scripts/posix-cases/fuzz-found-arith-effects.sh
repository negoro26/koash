#### arith-let-syntax-error-reads-operands-first
x=3
set -u
let 'v - = x++'
echo not-reached

#### arith-let-unterminated-paren-reads-operands-first
set -u
let 'v = (s0xff'
echo not-reached

#### arith-command-string-value-reads-first-word-under-nounset
s='Hello World'
set -u
if (( s * 255 )); then echo yes; else echo no; fi
echo not-reached

#### arith-expansion-string-value-reads-first-word-under-nounset
s='Hello World'
set -u
echo $(( s + 1 ))
echo not-reached

#### arith-cond-string-value-reads-first-word-under-nounset
s='Hello World'
set -u
[[ s -eq 1 ]]
echo not-reached

#### arith-cond-unbound-variable-aborts
set -u
[[ u -eq 1 ]]
echo not-reached

#### arith-cond-syntax-error-status-and-continue
s='1 +'
[[ s -eq 1 ]]; echo "rc=$?"
[[ 1/0 -eq 1 ]]; echo "rc=$?"
echo next

#### arith-subscript-string-value-reads-first-word-under-nounset
s='Hello World'
arr=(1 2)
set -u
echo ${arr[s]}
echo not-reached

#### arith-let-applies-effects-before-syntax-error
x=3
let 'x++, y = ('; echo "rc=$? x=$x y=${y-}"
let 'x++, y = 2 +'; echo "rc=$? x=$x y=${y-}"
let 'y = x-- 1 $z'; echo "rc=$? x=$x y=${y-}"

#### arith-let-operand-expected-keeps-postfix-effect
let 'v = x-- $i 9223372036854775807'; echo "x=$x v=${v-}"

#### arith-let-assignment-to-non-variable-keeps-prefix-effect
let 'v = ++x = 9'; echo "x=$x v=${v-}"

#### arith-let-malformed-number-drops-pending-assignment
let 'a = 1, b = a++ 08'; echo "rc=$? a=${a-} b=${b-}"
let 'c = d++ 08'; echo "rc=$? c=${c-} d=${d-}"

#### arith-expansion-ternary-effects-before-assignment-error
y=5
echo "$(($y ? y-- = ))v=${v-}"
echo "y=$y v=${v-}"

#### arith-string-value-effects-before-syntax-error
x=3 s='x++ + '
(( s )); echo "rc=$? x=$x"
[[ s -eq 1 ]]; echo "rc=$? x=$x"

#### arith-string-value-short-circuit-effects-before-syntax-error
x=0 s='x && y++ +'
(( s )); echo "rc=$? x=$x y=${y-}"
x=1 s='x && y++ +'
(( s )); echo "rc=$? x=$x y=${y-}"
x=3 s='x-- ? y++ : '
(( s )); echo "rc=$? x=$x y=${y-}"
