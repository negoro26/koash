#### a script can check which bash it runs in
echo "${BASH_VERSINFO[0]} ${BASH_VERSINFO[1]} ${#BASH_VERSINFO[@]} ${BASH_VERSINFO[4]}"; ((BASH_VERSINFO[0] >= 4)) && echo new; [[ ${BASH_VERSINFO} -ge 4 ]] && echo enough
if ((BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 3))); then echo "needs bash 4.3"; exit 1; fi; echo runs

#### BASH_VERSINFO is read-only
(BASH_VERSINFO=(1)) 2>/dev/null; echo "$? ${BASH_VERSINFO[0]}"; unset BASH_VERSINFO 2>/dev/null; echo "$? ${BASH_VERSINFO[0]}"

#### BASH_LINENO names the line of each call
f() {
  echo "${BASH_LINENO[*]}|${#BASH_LINENO[@]}|$BASH_LINENO"
  g
}
g() { echo "${BASH_LINENO[*]}|${FUNCNAME[*]}"; }
f
f; g
echo "${BASH_LINENO[*]}"

#### a stack trace as scripts print it
trace() { local i; for ((i = 1; i < ${#FUNCNAME[@]}; i++)); do echo "${FUNCNAME[i]}:${BASH_LINENO[i-1]}"; done; }
one() { trace; }
two() {
  one
}
two

#### GROUPS holds the group ids and ignores assignments
[[ " $(id -G) " == *" ${GROUPS[0]} "* ]] && echo known; ((${#GROUPS[@]} == $(id -G | wc -w))) && echo all; GROUPS=(7); echo "$?"; [[ ${GROUPS[0]} == "$(id -g)" ]] && echo kept

#### SRANDOM is a new number each time
[[ $SRANDOM =~ ^[0-9]+$ ]] && echo number; [[ $SRANDOM$SRANDOM != "$SRANDOM$SRANDOM" ]] && echo changes; ((SRANDOM >= 0)) && echo ok

#### cd prints the folder it found through CDPATH
mkdir -p a/b c; CDPATH=.; x=$(cd a); echo "${x##*/}"; CDPATH=a; x=$(cd b); echo "${x##*/}"; CDPATH=; x=$(cd a); echo "[$x]"; CDPATH=:a; x=$(cd c); echo "[$x]"; unset CDPATH; x=$(cd c); echo "[$x]"; CDPATH=a; x=$(cd c); echo "[$x]"
