#### coproc connects both ends of the default name
coproc { echo hi; read l; echo "got $l"; read l; }
echo "${#COPROC[@]}" "${!COPROC[@]}"; [[ $COPROC_PID == "$!" ]] && echo same
read x <&"${COPROC[0]}"; echo "$x"; echo yo >&"${COPROC[1]}"; read x <&"${COPROC[0]}"; echo "$x"

#### a named coproc, its status, and the names gone after wait
coproc NM { cat; exit 4; }
echo a >&"${NM[1]}"; read -u "${NM[0]}" x; echo "$x"
p=$NM_PID; exec {NM[1]}>&-; wait "$p"; echo "$? [${NM[*]}] [$NM_PID]"

#### coproc runs a simple command with arguments and redirections
coproc cat -n 2>/dev/null
echo l1 >&"${COPROC[1]}"; exec {r}<&"${COPROC[0]}"; eval "exec ${COPROC[1]}>&-"; cat <&"$r"; wait

#### coproc runs a loop
coproc for i in 1 2 3; do read x; echo "$i$x"; done
echo a >&"${COPROC[1]}"; read -u "${COPROC[0]}" x; echo "$x"
echo b >&"${COPROC[1]}"; read -u "${COPROC[0]}" x; echo "$x"; exec {COPROC[1]}>&-; wait; echo $?

#### the descriptors stay out of subshells, pipelines and programs
coproc W { cat; }
(echo in >&"${W[1]}") 2>/dev/null; echo "sub $?"
{ echo pg >&"${W[1]}"; } 2>/dev/null | cat; echo "${PIPESTATUS[0]}"
{ echo bg >&"${W[1]}"; } 2>/dev/null & wait $!; echo "bg $?"
sh -c "echo ext 2>/dev/null >&${W[1]}" 2>/dev/null || echo closed
echo here >&"${W[1]}"; read -u "${W[0]}" a; echo "$a"

#### command substitution can use the descriptors
coproc W { cat; }
v=$(echo cs >&"${W[1]}"); echo $?; read -u "${W[0]}" a; echo "$a"

#### a finished coproc takes its variables with it
coproc exit 3; sleep .3; echo "[${COPROC[*]}] [$COPROC_PID]"
coproc false; wait "$!"; echo "rc $?"

#### the name of a coproc can come from an expansion
n=DYN; coproc $n { read x; echo "dyn $x"; read x; }
echo 1 >&"${DYN[1]}"; read -u "${DYN[0]}" x; echo "$x"; exec {DYN[1]}>&-; wait

#### a bad name is an error
coproc 1a { :; } 2>/dev/null; echo "rc $?"

#### a coproc can be killed
coproc sleep 5; p=$!; kill "$p"; wait "$p" 2>/dev/null; echo "rc $?"

#### a coproc inside a function is global
f() { coproc FC { read x; echo "$x"; read x; }; }; f
echo z >&"${FC[1]}"; read -u "${FC[0]}" y; echo "$y"; exec {FC[1]}>&-; wait

#### a descriptor can be stored in and closed through an array element
exec {a[2]}>out; echo hi >&"${a[2]}"; exec {a[2]}>&-; cat out; { echo x >&"${a[2]}"; }; echo $?
i=1; exec {b[i+1]}<out; read -u "${b[2]}" l; echo "$l"; declare -A m; exec {m[k]}<out; read -u "${m[k]}" l; echo "$l"

#### a loop reads a coproc until it ends
coproc G { read n; while (( n > 0 )); do echo "$((n--))"; done; echo end; read x; }
echo 3 >&"${G[1]}"; while read -r -u "${G[0]}" l && [[ $l != end ]]; do echo "$l"; done; echo bye >&"${G[1]}"; wait

#### cat answers each line as it comes
coproc cat
for i in 1 2 3; do echo "$i" >&"${COPROC[1]}"; read -u "${COPROC[0]}" x; echo "got $x"; done
