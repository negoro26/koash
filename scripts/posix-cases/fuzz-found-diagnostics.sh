#### diagnostics-command-not-found-follows-stderr-into-pipe
nonexist 2>&1 | wc -l
true | nonexist 2>&1 | wc -l

#### diagnostics-builtin-error-follows-stderr-into-pipe
cd nonexist 2>&1 | wc -l
umask 999 2>&1 | wc -l

#### diagnostics-stderr-redirect-hides-and-captures
nonexist 2>/dev/null
echo "rc=$?"
{ nonexist; } 2>err.txt
wc -l < err.txt
cd nonexist 2>/dev/null
echo "rc=$?"

#### diagnostics-stdout-only-pipe-leaves-stderr-alone
nonexist 2>&1 >/dev/null | wc -l
nonexist 2>/dev/null | wc -l

#### prefix-assignments-apply-left-to-right
a=2 b=$a eval echo \$b
f() { echo "$a $b"; }
a=3 b=$a f
a=4 b=$a sh -c 'echo $b'
a=5 echo "[$a]"
echo "[${a-unset}][${b-unset}]"

#### prefix-assignment-later-value-sees-earlier-in-same-command
x=1 y=$x z=$y eval echo "\$x\$y\$z"

#### noclobber-refuses-existing-regular-file
echo old > f.txt
set -C
echo new > f.txt
echo "rc=$?"
cat f.txt

#### noclobber-clobber-operator-overrides
echo old > f.txt
set -o noclobber
echo new >| f.txt
echo "rc=$?"
cat f.txt

#### noclobber-append-and-new-files-are-fine
echo old > f.txt
set -C
echo more >> f.txt
echo fresh > g.txt
cat f.txt g.txt

#### noclobber-allows-device-files
set -C
echo hidden > /dev/null
echo "rc=$?"

#### noclobber-can-be-turned-off
echo old > f.txt
set -C
set +C
echo new > f.txt
cat f.txt

#### noclobber-both-streams-redirect-refuses-existing
echo old > f.txt
set -C
echo new &> f.txt
echo "rc=$?"
cat f.txt

#### set-dash-o-lists-options-as-text-when-piped
set -e
set -o | while read -r name state; do [ "$name" = errexit ] && echo "$name=$state"; done
set +e
set -o | while read -r name state; do [ "$name" = errexit ] && echo "$name=$state"; done

#### set-dash-o-text-works-with-grep
set -u
set -o | grep '^nounset[[:space:]]*on$' | wc -l
set -o > opts.txt
grep '^noglob[[:space:]]*off$' opts.txt | wc -l

#### set-without-arguments-lists-variables-for-pipe
plain=1
spaced='x y'
quoted="it's"
arr=(p 'q r')
set | grep -E '^(plain|spaced|quoted|arr)='

#### set-without-arguments-writes-variables-to-file
nm=value
set > vars.txt
grep '^nm=value$' vars.txt | wc -l

#### readonly-assignment-with-redirect-aborts-rest-of-line
readonly ro=1
ro=2 2>/dev/null; echo same-line
echo next-line
echo "$ro"
