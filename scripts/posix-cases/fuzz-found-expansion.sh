#### pattern-replace-escaped-slash
p=/usr/local/lib/file.tar.gz
echo "${p//\//:}"
echo "${p/\//_}"
echo "${p//[.]/-}"

#### replacement-text-with-escaped-slash
a=hello
echo "${a/l/\/}"
echo "${a//l/\/}"

#### default-word-splits-when-unquoted
echo ${u:-a  b   c}
set -- ${u:-x   y}
echo "$#"
printf '<%s>' ${u:-d:e f}
echo

#### command-substitution-from-file-shorthand
echo a > f1
echo "$(<f1)"
x=$(<f1)
echo "[$x]"

#### command-substitution-status-visible-in-same-command
echo $(exit 7) $?
echo "$(false)" $?
echo "$(exit 4)$(exit 5)" $?

#### dollar-dash-has-default-flags
echo "$-"
echo "${#-}"

#### pwd-variable-set-at-startup
echo "${PWD:+set}"
[ "$PWD" = "$(pwd)" ] && echo same

#### test-v-with-array-element
arr=(one 'two words' three)
[[ -v arr[1] ]] && echo set
[[ -v arr[7] ]] || echo unset

#### indices-expansion-in-quotes
arr=(one 'two words' three)
printf '<%s>' "${!arr[*]}"
echo
printf '<%s>' "${!arr[@]}"
echo

#### funcname-variable
f() { echo "$FUNCNAME ${#FUNCNAME[@]}"; g; }
g() { echo "${FUNCNAME[1]}"; }
f

#### bash-version-is-set
[[ -n $BASH_VERSION ]] && echo yes
echo "${BASH_VERSION%%.*}"

#### lineno-variable
echo $LINENO
echo $LINENO

#### bash-source-is-script-name
echo "${BASH_SOURCE[0]##*/}"

#### anchored-empty-pattern-replacement
s=abc
echo "${s/#/>}" "${s/%/<}"
e=''
echo "[${e//*/x}]" "[${e/#/>}]" "[${e/%/<}]"

#### default-word-splits-for-array-alternate-value
arr=('two words' three)
for t in ${arr[@]:+A B}; do echo "<$t>"; done
printf '<%s>' x${arr[*]:+A B}y
echo

#### ifs-has-default-value
echo "${#IFS}"
printf '%s' "$IFS" | od -An -c
f() { local IFS=,; echo "$*"; }
f a b c
echo "${#IFS}"

#### random-variable-is-set
echo "${RANDOM:+set}"
[ "$RANDOM" -ge 0 ] && [ "$RANDOM" -lt 32768 ] && echo in-range

#### test-v-with-associative-element
declare -A m
m[x]=1
[[ -v m[x] ]] && echo has-x
[[ -v m[z] ]] || echo no-z
