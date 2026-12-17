#### option test sees noclobber
set -o noclobber
[ -o noclobber ]; echo $?
[[ -o noclobber ]]; echo $?
set +o noclobber
[ -o noclobber ]; echo $?
[[ -o noclobber ]]; echo $?

#### option test follows every set option
set -o errexit -o noglob -o nounset -o pipefail
for o in errexit noglob nounset pipefail noclobber hashall nosuchoption; do
  [ -o $o ]; a=$?
  [[ -o $o ]]; echo "$o $a $?"
done

#### shopt reads back what it set
shopt -s extglob; shopt extglob; echo $?
shopt -q extglob; echo $?
shopt -u extglob; shopt extglob; echo $?
shopt -q extglob; echo $?

#### shopt listing follows ignored options
shopt -s extglob lastpipe
shopt -s | while read n s; do case $n in extglob|lastpipe) echo "$n $s";; esac; done
shopt -u extglob
shopt -s | while read n s; do case $n in extglob|lastpipe) echo "$n $s";; esac; done

#### set -o lists every option
set -o

#### set -o lists changed options
set -o noclobber -o pipefail
set -o | while read n s; do case $n in noclobber|pipefail|errexit) echo "$n $s";; esac; done
