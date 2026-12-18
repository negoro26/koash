#### grep status drives if, while, && and || like GNU grep
printf 'alpha\nbeta\n' > g
if grep alpha g >/dev/null; then echo yes; else echo no; fi
if grep zzz g >/dev/null; then echo yes; else echo no; fi
grep alpha g >/dev/null && echo and-hit
grep zzz g >/dev/null || echo or-miss
if ! grep zzz g >/dev/null; then echo negated; fi
n=0; while grep -q zzz g; do n=1; break; done; echo n=$n
for w in alpha zzz beta; do grep -q $w g && echo found:$w; done

#### grep status in plain, inverted, counting and listing modes
printf 'alpha\nbeta\n' > g
printf 'gamma\n' > h
grep alpha g; echo rc=$?
grep zzz g; echo rc=$?
grep -v alpha g; echo rc=$?
grep -v . g; echo rc=$?
grep -c alpha g; echo rc=$?
grep -c zzz g; echo rc=$?
grep -c alpha g h; echo rc=$?
grep -c zzz g h; echo rc=$?
grep -l alpha g h; echo rc=$?
grep -l zzz g h; echo rc=$?
grep -lc alpha g h; echo rc=$?
grep -vc zzz g; echo rc=$?

#### grep status with missing operands follows GNU precedence
printf 'alpha\n' > g
grep alpha g missing >/dev/null 2>&1; echo rc=$?
grep zzz g missing 2>/dev/null; echo rc=$?
grep -q alpha missing g 2>/dev/null; echo rc=$?
grep -q alpha g missing 2>/dev/null; echo rc=$?
grep -q zzz g missing 2>/dev/null; echo rc=$?
grep -c alpha g missing 2>/dev/null; echo rc=$?
grep -c zzz g missing 2>/dev/null; echo rc=$?
grep -sc zzz g missing; echo rc=$?
grep alpha . 2>/dev/null; echo rc=$?
grep -E '(' g 2>/dev/null; echo rc=$?

#### grep status inside pipelines and PIPESTATUS
printf 'alpha\nbeta\n' > g
echo a | grep b; echo "$? ${PIPESTATUS[*]}"
echo a | grep a; echo "$? ${PIPESTATUS[*]}"
cat g | grep zzz | wc -l; echo "$? ${PIPESTATUS[*]}"
cat g | grep alpha | wc -l; echo "$? ${PIPESTATUS[*]}"
cat g | grep -c zzz; echo "$? ${PIPESTATUS[*]}"
cat g | grep -c alpha; echo "$? ${PIPESTATUS[*]}"
cat missing 2>/dev/null | grep zzz; echo "$? ${PIPESTATUS[*]}"
cat g | grep alpha | head -n 1; echo "$? ${PIPESTATUS[*]}"
cat g | grep zzz | head -n 1; echo "$? ${PIPESTATUS[*]}"
grep alpha g | grep zzz; echo "$? ${PIPESTATUS[*]}"
printf '' | grep a; echo "$? ${PIPESTATUS[*]}"
set -o pipefail
cat g | grep zzz | wc -l >/dev/null; echo rc=$?
cat g | grep alpha | wc -l >/dev/null; echo rc=$?

#### grep status survives command substitution, functions and command
printf 'alpha\nbeta\n' > g
x=$(grep -c zzz g); echo "$x rc=$?"
x=$(grep alpha g); echo "$x rc=$?"
x=$(grep zzz g); echo "[$x] rc=$?"
f() { grep -q "$1" g; }
f alpha; echo rc=$?
f zzz; echo rc=$?
command grep zzz g; echo rc=$?
command grep alpha g; echo rc=$?
(grep zzz g); echo rc=$?
{ grep zzz g; } ; echo rc=$?

#### grep -c prints counts and file prefixes like GNU
printf 'alpha\nbeta\nalpha\n' > g
printf 'gamma\n' > h
mkdir -p dd/sub; printf 'alpha\n' > dd/a; printf 'beta\n' > dd/sub/b
grep -c alpha g
grep -c zzz g
grep -c alpha g h
grep -c zzz g h
grep -cH alpha g
grep -c alpha - < g
grep -rc alpha dd | sort
grep -c alpha g missing 2>/dev/null
cat g | grep -c alpha

#### grep -l and -r name files as typed
printf 'alpha\n' > g
printf 'gamma\n' > h
mkdir -p dd/sub; printf 'alpha\n' > dd/a; printf 'alpha\n' > dd/sub/b; printf 'alpha\n' > dd/.hid
grep -l alpha g h
grep -l zzz g h
grep -rl alpha dd | sort
grep -rl alpha dd/ | sort
grep -rl alpha ./dd | sort
grep -rl zzz dd; echo rc=$?
cd dd; grep -rl alpha | sort; cd ..
printf 'alpha\n' | grep -l alpha
