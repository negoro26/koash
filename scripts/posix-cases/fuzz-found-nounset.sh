#### nounset-ifs-is-set-by-default
set -u
oldifs=$IFS
echo "${#oldifs}"
echo "${IFS+set}"

#### nounset-length-of-unset-array-is-error
set -u
echo "${#arr[@]}"; echo same-line
echo next-line
