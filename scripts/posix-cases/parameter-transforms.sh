#### case transforms: scalars, elements, lists
x='hello World' a=(foo 'b c' '')
printf '<%s>' "${x@U}" "${x@u}" "${x@L}" "${a@U}" "${a[1]@U}" "${a[@]@u}" "${a[*]@U}" "${a[*]@L}"; echo
printf '<%s>' ${x@U} ${a[@]@u}; echo
set -- pos 'q r'; printf '<%s>' "${@@U}" "${*@u}" "${1@U}" ${@@U}; echo

#### case transforms map one character to one character
LC_ALL=C.UTF-8
s='éa ß'; echo "${s@U}" "${s@u}" "${s^^}"; s=Éa; echo "${s@L}" "${s,,}"; s=' ab'; echo "${s@u}"

#### escape transform
s='a\tb\x41\101\e[0m\q\\\c?z\'; printf %s "${s@E}" | od -An -c
s="it's"; echo "${s@E}"; s='a\0b'; echo "${s@E}"; s='\"\?'; echo "${s@E}"
a=('x\ty' 'z\n'); printf '<%s>' "${a[@]@E}"; echo

#### prompt transform: escapes, then expansions
u=v; c='$(echo $u) ${u} "q" `echo hi` \$u \\ \q $((1+2)) *'; echo "${c@P}"
c='a\nb\ec\[x\]\101\7z\0a'; printf %s "${c@P}" | od -An -c
c='$u\'; echo "${c@P}"; c='${nn:-"d q"}'; echo "${c@P}"; c='\"x\"'; echo "${c@P}"
c=('a\\n' '$u'); printf '<%s>' "${c[@]@P}"; echo

#### prompt transform keeps the last status
c='$(exit 3)'; false; echo "${c@P}$?"

#### prompt transform: directories
mkdir -p a/b/c '$u'; HOME=$PWD; c='\w|\W'; echo "${c@P}"; cd a/b/c; echo "${c@P}"
PROMPT_DIRTRIM=1; echo "${c@P}"; PROMPT_DIRTRIM=2; echo "${c@P}"; cd "$HOME/\$u"; echo "${c@P}"
cd /; echo "${c@P}"; cd /usr/bin; echo "${c@P}"

#### prompt transform: dates and names
c='\D{%Y}'; [[ ${c@P} == 20[0-9][0-9] ]] && echo year
c='\t \T \A'; [[ ${c@P} == ??:??:??' '??:??:??' '??:?? ]] && echo times
c='\u@\h'; [[ ${c@P} == ?*@?* ]] && echo names

#### assignment transform: scalars and attributes
x='a b'; declare -i n=5; declare -r r=1; declare -x e="it's"; declare -l lo=ABC; declare -u up=abc; v=
printf '%s\n' "${x@A}" "${n@A}" "${r@A}" "${e@A}" "${lo@A}" "${up@A}" "${v@A}" "${nosuch@A}"
declare -i un; export ex; echo "${un@A}" "${ex@A}"; echo ${x@A}; declare -rx rx=1; echo "${rx@A}"

#### assignment transform: arrays
a=(foo 'b c' '' 'd$e' $'n\nl') s=x; declare -A m=(['a b']="c'd"); declare -ai an=(1 2); h=([3]=x); e=()
echo "${a[*]@A}"; echo "${m[*]@A}"; echo "${an[*]@A}"; printf '<%s>' "${a[@]@A}" "${s[@]@A}" "${e[@]@A}"; echo
printf '<%s>' "${a@A}" "${a[1]@A}" "${a[9]@A}" "${h@A}" "${m[a b]@A}" "${m@A}" "${e@A}"; echo
printf '<%s>' ${a[@]@A}; echo; IFS=,; printf '<%s>' "${an[@]@A}" "${an[*]@A}"; echo

#### assignment transform: positional parameters
set -- a 'b c'; printf '<%s>' "${@@A}" "${*@A}" "${1@A}" ${@@A}; echo
IFS=,; printf '<%s>' "${@@A}" "${*@A}"; echo

#### the assignment transform reads back
a=('x y' "q'r" '$z') b=${a[*]}; saved=${a[*]@A}; unset a; eval "$saved"; [[ ${a[*]} == "$b" ]] && echo same

#### attribute transform
x=1; declare -i n; declare -rx rx=1; declare -A m=([k]=v); a=(1 2 3); declare -u up=q; declare -ai an=(1 2)
printf '<%s>' "${x@a}" "${n@a}" "${rx@a}" "${m@a}" "${m[k]@a}" "${a@a}" "${a[@]@a}" "${a[*]@a}" "${a[9]@a}" "${up@a}" "${an[@]@a}"; echo
set -- a b; printf '<%s>' "${@@a}" "${*@a}" "${1@a}"; echo; echo "${UID@a}" "${RANDOM@a}" "${nosuch@a}."

#### pair transforms
declare -A m=(['a b']="c'd"); b=('a b' $'n\nl' '$x' '') s='p q'
printf '<%s>' "${b[@]@K}" "${b[*]@K}" "${m[@]@K}" "${b@K}" "${b[0]@k}" "${s@K}" "${s[@]@k}"; echo
printf '<%s>' "${b[@]@k}" "${m[@]@k}" "${b[*]@k}"; echo; printf '<%s>' ${m[@]@k} ${b[*]@K}; echo
set -- u 'v w'; printf '<%s>' "${@@K}" "${*@k}"; echo; IFS=,; printf '<%s>' "${b[*]@k}" "${b[*]@Q}" "${b[*]@a}"; echo

#### transforms of nothing: how many words
n() { echo $#; }
e=(); declare -A em=(); set --
n "${nosuch[@]@A}"; n "${nosuch@A}"; n "${nosuch[@]@U}"; n "${nosuch@U}"; n ${nosuch@U}
n "${e[@]@A}"; n "${e[@]@a}"; n "${e[@]@K}"; n "${e[@]@k}"; n "${e[*]@K}"; n "${em[@]@K}"
n "${@@A}"; n "${*@A}"; n "${@@a}"; n "${@@K}"; n "${@@Q}"; s=1; n "${s[@]@a}"

#### transforms through indirection and references
x='q w'; a=(1 'b c'); p=x; echo "${!p@Q}" "${!p@A}" "${!p@U}" "[${!p@a}]"
p='a[@]'; printf '<%s>' "${!p@Q}" "${!p@A}" "${!p@K}" "${!p@a}"; echo
declare -rx rx=v; declare -n r=rx; echo "${r@A}" "${r@a}"

#### transforms of unset variables under nounset
( set -u; echo "${nosuch@Q}" ) 2> /dev/null; echo $?
( set -u; echo "${nosuch@a}" ) 2> /dev/null; echo $?
( set -u; declare -i n; echo "${n@A}" ) 2> /dev/null; echo $?
( set -u; a=(1); echo "${a[7]@Q}" ) 2> /dev/null; echo $?
( set -u; set --; echo "${@@Q}${nosuch[@]@A}" ); echo $?

#### an unknown transform is a bad substitution when it runs
echo before
( x=1; echo "${x@Z}"; echo after ) 2> /dev/null; echo $?
( x=1; echo "${x@}"; echo after ) 2> /dev/null; echo $?
( x=1; echo "${x@QQ}"; echo after ) 2> /dev/null; echo $?
if false; then echo "${x@Z}"; fi; echo end
