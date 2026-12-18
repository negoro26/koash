#### nounset-ifs-is-set-by-default
set -u
oldifs=$IFS
echo "${#oldifs}"
echo "${IFS+set}"

#### nounset-length-of-unset-array-is-error
set -u
echo "${#arr[@]}"; echo same-line
echo next-line

#### nounset-operand-not-expanded-for-unset-array-trim
set -u
printf 'x%sy\n' "${nope[*]#$et/}" "${emp[@]%%$et}"
arr=()
printf 'x%sy\n' "${arr[*]#$et/}"

#### nounset-operand-not-expanded-for-unset-array-replace
set -u
printf 'x%sy\n' "${nope[*]/"?"*/$bdflt}" "${nope[@]//$qe/'*'}" "${nope[@]/#$qe/$bdflt}"

#### nounset-operand-not-expanded-for-unset-array-case-and-slice
set -u
printf 'x%sy\n' "${nope[@]^^$et}" "${nope[*],$et}" "${nope[@]:$et:$ez}"

#### nounset-operand-not-expanded-for-unset-scalar
set -u
unset u
printf 'x%sy\n' "${u#$et}" "${u//$et/$ez}" "${u^$et}" "${u:$et}"

#### nounset-operand-of-set-array-is-expanded
set -u
arr=(a b)
echo "${arr[*]#$et}"
echo after

#### nounset-operand-of-nonempty-scalar-is-expanded
set -u
v=val
echo "${v//$et/x}"
echo after

#### nounset-last-background-pid-is-unbound-without-a-job
set -u
echo $!
echo not-reached

#### nounset-last-background-pid-defaults-are-allowed
set -u
echo "${!-d}" "${!:-d}" "${!+x}" end
tr -d $?$!
echo not-reached
