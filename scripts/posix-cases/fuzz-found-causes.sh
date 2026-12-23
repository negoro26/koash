#### a pipeline stage that fails to expand fails alone
true | echo $((1/0)) | cat; echo "after $? ${PIPESTATUS[*]}"
true | cat ${nope:?gone} | cat; echo "after $? ${PIPESTATUS[*]}"
set -u
true | echo $nope | cat; echo "after $? ${PIPESTATUS[*]}"
echo $nope | cat; echo "after $? ${PIPESTATUS[*]}"
true | cat $nope; echo "after $? ${PIPESTATUS[*]}"
x=$(true | echo $nope | wc -l); echo "x=$x"

#### pipefail and errexit still see the failed stage
(set -euo pipefail; echo $nope | cat; echo no); echo "rc $?"
(set -eu; echo $nope | cat; echo yes); echo "rc $?"

#### a background command that fails to expand ends only its job
echo $((1/0)) & wait $!; echo "after $?"
set -u; echo $nope & wait $!; echo "after $?"

#### a here-document joins continued lines before it looks for the delimiter
cat <<EOF
backslash \
EOF
EOF
cat <<-EOF
	\
	joined
	a \
	b
	EOF
cat <<-EOF
\
	
EOF
cat <<'EOF'
quoted \
EOF
cat <<EOF
E\
OF

#### a delimiter joined from two lines ends the document in a child process too
{ cat; echo in; } <<END | cat
body
\
END
{ cat; } <<STOP &
ST\
OP
wait; echo after

#### an empty default for a list is one empty word
set -- a
for t in "${n[@]:-}"; do echo "[$t]"; done; for t in "${n[@]-}"; do echo "[$t]"; done
for t in "${n[@]}"; do echo no; done; for t in "${@:5}"; do echo no; done
for t in "${@:+}"; do echo "{$t}"; done
set --; for t in "${@:-}"; do echo "<$t>"; done; for t in "${@:+x}"; do echo no; done
for t in x"${n[@]:-}"; do echo "$t"; done; for t in "${y:-"$@"}"; do echo "($t)"; done
set -- ''; echo "${@:-x}" "${@-x}"; set -- '' ''; echo "${@:-x}"

#### an empty pattern changes the case of every character
p=file.tar; e=; echo "${p^^$e}" "${p^$e}" "${p^^""}"; P=ABC; echo "${P,,$e}" "${P,$e}"

#### text tools count lines, not rows
f() { cat; }
type f | head -n 1; type f | tail -n 1; type f | tail -n +2 | head -n 2; type f | grep -c .
export V=$'one\ntwo\nthree'; env | grep -A0 two; env | grep -c '^two$'

#### a background command expands once, and only in its own process
echo $(echo run >> log) & wait; true $(echo run >> log) & wait; /bin/echo $(echo run >> log) & wait
true | echo $(echo run >> log) & wait; x=$(echo run >> log) & wait; wc -l < log
i=0; echo $((i++)) & wait; /bin/echo $((i++)) & wait; /bin/echo ${n:=set} & wait; echo "i=$i n=$n"
f() { echo "f $1"; }; v='a b'; f $((i++)) & wait; /bin/echo "$v" $v > out & wait; cat out; echo "i=$i"
/bin/sleep 0 & wait $!; echo "rc $?"; V=1 /bin/sh -c 'echo $V' & wait
