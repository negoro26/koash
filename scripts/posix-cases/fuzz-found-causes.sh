#### a pipeline stage that fails to expand fails alone
echo a | echo $((1/0)) | cat; echo "after $? ${PIPESTATUS[*]}"
echo a | cat ${nope:?gone} | cat; echo "after $? ${PIPESTATUS[*]}"
set -u
echo a | echo $nope | cat; echo "after $? ${PIPESTATUS[*]}"
echo $nope | cat; echo "after $? ${PIPESTATUS[*]}"
echo a | cat $nope; echo "after $? ${PIPESTATUS[*]}"
x=$(echo b | echo $nope | wc -l); echo "x=$x"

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
