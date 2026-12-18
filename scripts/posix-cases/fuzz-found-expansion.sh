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

#### default-word-keeps-quoted-text-unsplit
echo ${u:-"a b  c"}
l=set
printf '<%s>' ${l+'s q'}
echo
printf '<%s>' ${u:-'x  y' z  w} "${u:-"p  q"}"
echo
printf '<%s>' ${u:-\ e  f}
echo

#### indirect-through-argument-count-is-last-positional
set -- a b c
echo "${!#}"
set --
echo "${!#}" | sed "s,.*/,,"

#### length-of-argument-count
echo ${##}
set -- 1 2 3 4 5 6 7 8 9 10 11
echo ${##} ${#}

#### positional-slices-count-zero-as-first
set -- a b c
for x in "${@:0}"; do echo "${x##*/}"; done
echo ---
for x in "${@:0:2}"; do echo "${x##*/}"; done
echo ---
for x in "${@: -1}" "${*: -3:1}"; do echo "${x##*/}"; done
echo ---
for x in "${@: -4}"; do echo "${x##*/}"; done
set --
for x in "${@: -1}"; do echo "${x##*/}"; done

#### slice-with-empty-offset-is-bad-substitution
s=abcd
echo "${s: }" "${s::}" "${s:1:}" "${s::1}"
echo "${s:}"; echo same-line
echo next-line

#### bad-substitution-in-command-word-sets-status
"${s:}"echo
echo "rc=$?"

#### unresolvable-negative-subscript-reads-as-empty
a=(1 2)
printf '<%s>' "${emp[-2]}" "${a[-3]}" $((a[-3])) "${a[-1]}"
echo "rc=$?"

#### expansion-single-quotes-quote-the-pattern-and-replacement-in-double-quotes
v=a-b
echo "${v/-/'*'}" "${v/'-'/x}" "${v#'a'}" "${v%'b'}" "${v^^'a'}"
echo "${v//-/$'\t'}" | od -c | head -1
l='a:b::c:'
printf '%s\n' "${l/[[:alpha:]]/'s q'}"
v='a*b'
echo "${v/'*'/X}" "${v#'a*'}"

#### expansion-single-quotes-stay-literal-in-default-operands-in-double-quotes
v=a-b
echo "${v:-'q'}" "${u:-'q'}" "${v:+'q'}" "${u:='q'}" "${u-'z'}"
