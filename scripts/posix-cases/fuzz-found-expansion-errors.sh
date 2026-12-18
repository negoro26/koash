#### expansion-error-negative-substring-aborts-the-line
n=42
echo pre${n:2: -1}post; echo same-line
echo next-line
a=(1 2 3)
echo ${a[@]:1: -2}; echo same-line
echo ${@:1:-2}; echo same-line
echo end

#### expansion-error-invalid-indirect-aborts-the-line
x='a b'
echo ${!x}; echo same-line
x=
echo ${!x}; echo same-line
x=a-b
echo ${!x}; echo same-line
echo next-line

#### expansion-error-bad-subscript-assignment-aborts-the-line
z[-1]=q; echo same-line
echo next-line
arr=(a)
arr[-5]=q; echo same-line
z[0xffffffffffffffff]=q; echo same-line
echo end

#### expansion-error-cannot-assign-aborts-the-line
echo ${@:=x}; echo same-line
echo ${nope[*]:=x}; echo same-line
echo next-line

#### expansion-error-bad-subscript-read-continues
arr=(a)
echo "[${arr[-5]}]"; echo same-line
echo "[${arr[-5]-d}]"
echo "[${nope[-1]-unset}]"

#### expansion-error-negative-substring-continues-under-errexit
set -e
n=42
echo pre${n:2: -1}post; echo same-line
echo next-line

#### expansion-error-arithmetic-continues-under-errexit
set -e
echo $((1/0)); echo same-line
a=$((1/0)); echo same-line
echo next-line

#### expansion-error-invalid-indirect-exits-under-errexit
set -e
x='a b'
echo ${!x}
echo not-reached

#### expansion-error-bad-subscript-assignment-exits-under-errexit
set -e
z[-1]=q
echo not-reached

#### expansion-error-cannot-assign-exits-under-errexit
set -e
echo ${@:=x}
echo not-reached

#### expansion-error-readonly-assignment-exits-under-errexit
set -e
readonly r=1
r=2
echo not-reached

#### expansion-error-bad-subscript-read-exits-under-errexit
set -e
arr=(a)
echo "${arr[-5]}"
echo not-reached

#### expansion-error-unbound-array-length-exits-under-errexit
set -eu
echo ${#arr[@]}
echo not-reached

#### expansion-error-in-subshell-and-condition-under-errexit
set -e
(z[-1]=q; echo in-sub); echo "after-sub rc=$?"
echo not-reached

#### expansion-error-bad-substitution-aborts-the-line
echo ${w:}; echo same-line
echo next-line

#### expansion-error-bad-substitution-exits-under-errexit
set -e
echo ${w:}
echo not-reached
