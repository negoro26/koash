#### arith-signed-octal-literals-and-variables
x=-010; y=+010; z=010
echo $((x)) $((y)) $((z)) $((-010)) $((+010)) $((x + 1))

#### arith-base-64-digits
echo $((64#@)) $((64#_)) $((64#@ + 64#_)) $((0x10)) $((2#101))

#### arith-power-is-right-associative
echo $((2**3**2)) $((-2**2)) $((2**0))

#### arith-int-min-divided-by-minus-one-wraps
echo $((-9223372036854775808 / -1)) $((-9223372036854775808 % -1))

#### arith-short-circuit-skips-assignment
side=0
echo $((0 && (side = 77))) $side
echo $((1 || (side = 88))) $side
echo $((1 ? 5 : (side = 99))) $side

#### arith-variable-cycle-is-an-error-not-a-hang
a=b; b=a
echo $((a)); echo same-line
echo next-line

#### arith-compound-assignment-and-comma
a=1; b=2
echo $((a += 3, b *= 4, a + b)) $a $b

#### arith-ternary-else-branch-skips-increment
x=5
echo $((x > 3 ? x * 2 : ++x)) $x
