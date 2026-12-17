#### declare-no-args-lists-variables
foo=bar
declare | grep '^foo=bar$'

#### readonly-no-args-lists-readonly-variables
ro=1
readonly ro
readonly | grep '^declare -r ro='