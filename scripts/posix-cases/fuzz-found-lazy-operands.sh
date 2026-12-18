#### operand-trim-skipped-for-null-subject
k=0; u=; unset nu; emp=(); one=('')
: "${u#$((k++))}" "${u%%$((k++))}" "${nu#$((k++))}" "${emp[@]#$((k++))}" ${one[@]#$((k++))}
echo $k

#### operand-trim-single-empty-element-expanded-only-when-quoted
k=0; one=('')
: ${one[@]#$((k++))} ${one[*]%$((k++))}
echo $k
: "${one[@]#$((k++))}" "${one[*]%$((k++))}"
echo $k
set -- ''
: ${@#$((k++))}
echo $k
: "${*#$((k++))}"
echo $k

#### operand-trim-expanded-for-nonempty-subject
k=0; v=val; arr=(a b); two=('' '')
: "${v#$((k++))}" "${v%%$((k++))}" "${arr[@]#$((k++))}" "${two[*]#$((k++))}"
echo $k

#### operand-replace-and-case-skipped-for-unset-subject
k=0; unset nu; emp=(); declare -A as
: "${nu/$((k++))/$((k++))}" "${nu^$((k++))}" "${nu,,$((k++))}" "${emp[@]//$((k++))/$((k++))}" "${as[@]^^$((k++))}"
echo $k

#### operand-replace-and-case-expanded-for-empty-subject
k=0; u=
: "${u/$((k++))/$((k++))}" "${u^$((k++))}" "${u,,$((k++))}"
echo $k

#### operand-slice-skipped-for-unset-subject
k=0; unset nu; emp=()
: "${nu:$((k++))}" "${emp[@]:$((k++)):$((k++))}" "${nu:$((k++)):$((k++))}"
echo $k

#### operand-slice-expanded-for-empty-positionals
k=0; set --
: "${@:$((k++))}" "${*:$((k++))}" "${e:$((k++))}"
echo $k

#### operand-replace-pattern-before-replacement
v=abc
echo "${v/$((k=2))/$((k*10))}"
echo $k
