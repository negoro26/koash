#### a diff is applied by the system patch
printf 'a\nb\n' > f; printf -- '--- f\n+++ f\n@@ -1,2 +1,2 @@\n-a\n+B\n b\n' > p; patch -p0 < p; echo "$?"; cat f; patch -R f p; cat f; patch f < p > log; echo "$?"; patch --dry-run -p0 -i p > /dev/null; echo "$?"

#### diff piped into patch, as build scripts do
mkdir a b; echo one > a/x; echo two > b/x; diff -u a/x b/x | patch -p1 -d a > /dev/null; echo "$?"; cat a/x; diff -u a/x a/x | patch > /dev/null; echo "$?"

#### a patch that does not fit fails
echo q > f; printf -- '--- f\n+++ f\n@@ -1 +1 @@\n-a\n+B\n' | patch -s f > /dev/null; echo "$?"; cat f
